//! Public debug output is deliberately independent of user-controlled data.
//! No URL, selector, protocol identifier, script, header or payload is formatted.

use std::fmt;

// Handles and builders can hold secrets. Opaque output is still useful for
// Result::unwrap_err and for inclusion in a caller's derived Debug.
macro_rules! opaque {
    ($($ty:ident),+ $(,)?) => {$(
        impl fmt::Debug for crate::$ty {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.debug_struct(stringify!($ty)).finish_non_exhaustive()
            }
        }
    )+};
}

#[cfg(feature = "http")]
opaque!(
    Client,
    ClientBuilder,
    HttpSession,
    Request,
    Redirect,
    SiteContext
);
#[cfg(feature = "browser")]
opaque!(
    BrowserBuilder,
    Context,
    Locator,
    Capture,
    ResourceFilter,
    EventStream,
    PausedRequest,
    NetworkEvent
);
#[cfg(all(feature = "browser", feature = "http"))]
opaque!(HybridSession);

#[cfg(feature = "http")]
impl fmt::Debug for crate::Response {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Response")
            .field("status", &self.status())
            .field("redirects", &self.history().len())
            .field("bytes_read", &self.bytes_read())
            .field("cookie_issues", &self.cookie_issues())
            .finish_non_exhaustive()
    }
}

#[cfg(feature = "browser")]
mod browser {
    use super::fmt;
    use crate::{
        Browser, Captured, Navigation, NetworkRequest, NetworkResponse, Page, Subscription,
    };

    impl fmt::Debug for Browser {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("Browser")
                .field("selection", &self.selection())
                .finish_non_exhaustive()
        }
    }
    impl fmt::Debug for Page {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("Page")
                .field("engine", &self.engine())
                .field("cancelled", &self.cancellation().is_cancelled())
                .finish_non_exhaustive()
        }
    }
    impl fmt::Debug for Navigation {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("Navigation")
                .field("status", &self.status)
                .field("elapsed", &self.elapsed)
                .finish_non_exhaustive()
        }
    }
    impl<T> fmt::Debug for Captured<T> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                Self::Complete(_) => f.write_str("Complete(..)"),
                Self::Unavailable(reason) => f.debug_tuple("Unavailable").field(reason).finish(),
                Self::Skipped => f.write_str("Skipped"),
            }
        }
    }
    impl fmt::Debug for NetworkRequest {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("NetworkRequest")
                .field("redirect_step", &self.redirect_step)
                .field("headers", &self.headers)
                .field("post_data", &self.post_data)
                .finish_non_exhaustive()
        }
    }
    impl fmt::Debug for NetworkResponse {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("NetworkResponse")
                .field("status", &self.status)
                .field("headers", &self.headers)
                .finish_non_exhaustive()
        }
    }
    impl fmt::Debug for Subscription {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("Subscription")
                .field("stats", &self.stats())
                .finish_non_exhaustive()
        }
    }
}
