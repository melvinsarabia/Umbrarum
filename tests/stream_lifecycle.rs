//! Check the peer's view of a reader that exits while a chunked body is stalled.
#![cfg(feature = "http")]

use std::{io::ErrorKind, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::timeout,
};
use umbrarum::{CancellationToken, Client, Error, Result};

#[tokio::test]
async fn abandoned_http_bodies_release_the_socket_while_the_pool_lives() -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/body", listener.local_addr().unwrap());
    let client = Client::new()?;
    let session = client.session();
    let server = tokio::spawn(async move {
        for i in 0..16 {
            let (mut connection, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                assert!(request.len() < 8192);
                request.push(connection.read_u8().await.unwrap());
            }
            assert!(request.starts_with(b"GET /body HTTP/1.1\r\n"));
            connection
                .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n6\r\nprefix\r\n")
                .await
                .unwrap();
            // Deliberately withhold the terminating chunk. Waiting for a new
            // request on this connection could desynchronize the protocol.
            let mut unexpected = [0; 1];
            let peer = timeout(Duration::from_secs(3), connection.read(&mut unexpected))
                .await
                .expect("unconsumed body retained a stalled socket");
            match peer {
                Ok(0) => {}
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted
                    ) => {}
                result => panic!("unexpected read on retired connection {i}: {result:?}"),
            }
        }
    });
    for i in 0..16 {
        let stop = CancellationToken::new();
        let mut response = session
            .get(&url)
            .cancellation(stop.clone())
            .timeout(Duration::from_secs(5))
            .send()
            .await?;
        assert_eq!(response.chunk().await?.unwrap(), "prefix");
        if i % 2 == 1 {
            stop.cancel();
            assert!(matches!(response.chunk().await, Err(Error::Cancelled(_))));
        }
        drop(response);
    }
    timeout(Duration::from_secs(5), server)
        .await
        .unwrap()
        .unwrap();
    assert!(!session.cancellation().is_cancelled());
    Ok(())
}
