//! Window and viewport operations on the current Chrome target.

use super::Page;
use crate::{Bytes, Capability, Error, Result, WindowSize, deadline::Deadline};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

impl Page {
    /// Read the outer size of the Chrome window containing this tab.
    ///
    /// A minimized window reports its restored size. To measure the page's
    /// viewport in CSS pixels, evaluate `[innerWidth, innerHeight]` instead.
    ///
    /// # Errors
    /// Returns [`Error::Unsupported`] without [`Capability::WindowBounds`].
    /// Reports cancellation, timeout, a closed tab or a failed or malformed reply.
    pub async fn window_size(&self) -> Result<WindowSize> {
        self.selection().require(Capability::WindowBounds)?;
        Ok(self.chrome_window(self.deadline()?).await?.1)
    }

    /// Resize the Chrome window containing this tab and read back its outer size.
    ///
    /// This affects every tab in the same window. Use a normal, resizable
    /// window. Chrome or the desktop can constrain the requested dimensions.
    /// The returned size is the observation immediately after the command.
    /// Viewport layout and painting can finish later.
    ///
    /// # Errors
    /// Returns [`Error::Unsupported`] without [`Capability::WindowBounds`] or
    /// [`Error::Invalid`] for dimensions outside the [`WindowSize`] limits.
    /// Lookup, resize and verification share a deadline and page cancellation.
    /// If confirmation is lost after dispatch, [`Error::Uncertain`] means the
    /// resize may have taken effect. Umbrarum never repeats the command.
    pub async fn set_window_size(&self, width: u32, height: u32) -> Result<WindowSize> {
        self.selection().require(Capability::WindowBounds)?;
        WindowSize { width, height }.validate()?;
        let deadline = self.deadline()?;
        let (id, _) = self.chrome_window(deadline).await?;
        self.call(
            "Browser.setWindowBounds",
            json!({"windowId":id,"bounds":{"width":width,"height":height}}),
            deadline,
        )
        .await?;
        let (current, size) = self
            .chrome_window(deadline)
            .await
            .map_err(|e| e.uncertain("Browser.setWindowBounds"))?;
        if current != id {
            return Err(Error::Unexpected("window changed during resize")
                .uncertain("Browser.setWindowBounds"));
        }
        Ok(size)
    }

    async fn chrome_window(&self, deadline: Deadline) -> Result<(i32, WindowSize)> {
        let reply = self
            .call(
                "Browser.getWindowForTarget",
                json!({"targetId":self.target()}),
                deadline,
            )
            .await?;
        let id = reply["windowId"]
            .as_i64()
            .and_then(|id| i32::try_from(id).ok())
            .ok_or(Error::Unexpected("Chrome window ID"))?;
        let dimension = |name: &str| {
            reply["bounds"][name]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or(Error::Unexpected("Chrome window bounds"))
        };
        let size = WindowSize {
            width: dimension("width")?,
            height: dimension("height")?,
        }
        .validate()
        .map_err(|_| Error::Unexpected("Chrome window bounds"))?;
        Ok((id, size))
    }

    /// Capture the visible page viewport as PNG bytes.
    ///
    /// The image excludes the browser frame and anything outside the viewport.
    /// Its pixel dimensions depend on the device scale. The caller owns the
    /// bytes. Umbrarum neither saves the image nor logs its contents.
    ///
    /// # Examples
    /// ```no_run
    /// # async fn capture(page: &umbrarum::Page) -> Result<(), Box<dyn std::error::Error>> {
    /// let png = page.screenshot().await?;
    /// tokio::fs::write("viewport.png", png).await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    /// Returns [`Error::Unsupported`] without [`Capability::Screenshot`]. The
    /// 24 MiB CDP message limit includes base64 and JSON. Exceeding it closes
    /// the connection with [`Error::Limit`]. Also reports a closed page,
    /// cancellation, timeout, protocol failure or an invalid image response.
    pub async fn screenshot(&self) -> Result<Bytes> {
        self.selection().require(Capability::Screenshot)?;
        let deadline = self.deadline()?;
        let reply = self
            .call(
                "Page.captureScreenshot",
                json!({"format":"png","fromSurface":true,"captureBeyondViewport":false}),
                deadline,
            )
            .await?;
        deadline
            .run(&self.0.cancel, "screenshot decoding", async move {
                tokio::task::spawn_blocking(move || decode_png(&reply))
                    .await
                    .map_err(|_| Error::Unexpected("screenshot decoding worker"))?
            })
            .await
    }
}

fn decode_png(reply: &Value) -> Result<Bytes> {
    let data = reply["data"]
        .as_str()
        .ok_or(Error::Unexpected("screenshot data"))?;
    let image = STANDARD
        .decode(data)
        .map_err(|_| Error::Decode("screenshot base64"))?;
    // Check the PNG signature and framing without decompressing untrusted pixels.
    if image.len() < 57
        || !image.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")
        || !image.ends_with(b"\0\0\0\0IEND\xaeB\x60\x82")
    {
        return Err(Error::Decode("screenshot PNG"));
    }
    Ok(image.into())
}
