use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use awm_edge::{serve, EdgeClient};
use awm_gateway::peer::{EdgeOpener, WsPipe};
use awm_proto::WsMsg;

/// A client whose every channel runs `serve` with an echo stream: it greets with the path,
/// answers each message with itself and closes on "bye". A path holding "refused" fails.
fn duplex_client(opens: Arc<AtomicUsize>) -> EdgeClient {
    EdgeClient::with_opener(vec!["work".into()], Arc::new(move |_peer: &str, _wake: bool| {
        opens.fetch_add(1, Ordering::SeqCst);
        let (client_end, server_end) = tokio::io::duplex(1 << 16);
        let (cr, cw) = tokio::io::split(client_end);
        let (sr, sw) = tokio::io::split(server_end);
        tokio::spawn(serve(sr, sw, |path: String| async move {
            if path.contains("refused") {
                return Err("no such stream".to_string());
            }
            let (mine, theirs) = WsPipe::pair();
            let WsPipe { tx, mut rx } = theirs;
            tx.send(WsMsg::Text(path)).unwrap();
            tokio::spawn(async move {
                while let Some(m) = rx.recv().await {
                    if m == WsMsg::Text("bye".into()) {
                        let _ = tx.send(WsMsg::Close(Some("done".into())));
                        break;
                    }
                    let _ = tx.send(m);
                }
            });
            Ok(mine)
        }));
        Ok((Box::new(cr) as _, Box::new(cw) as _, None))
    }))
}

#[tokio::test]
async fn streams_overlap_on_one_warm_channel_and_end() {
    let opens = Arc::new(AtomicUsize::new(0));
    let c = duplex_client(opens.clone());
    assert_eq!(c.peers(), vec!["work".to_string()]);
    let mut a = c.open("work", "/hub/edge", false).await.unwrap();
    let mut b = c.open("work", "/mesh/tunnel/journal.stable.sock", false).await.unwrap();
    assert_eq!(a.rx.recv().await, Some(WsMsg::Text("/hub/edge".into())));
    assert_eq!(b.rx.recv().await, Some(WsMsg::Text("/mesh/tunnel/journal.stable.sock".into())));
    b.tx.send(WsMsg::Binary(vec![1, 2, 255])).unwrap();
    assert_eq!(b.rx.recv().await, Some(WsMsg::Binary(vec![1, 2, 255])));
    a.tx.send(WsMsg::Text("bye".into())).unwrap();
    assert_eq!(a.rx.recv().await, Some(WsMsg::Close(Some("done".into()))));
    assert_eq!(opens.load(Ordering::SeqCst), 1);

    let mut refused = c.open("work", "/mesh/tunnel/refused", false).await.unwrap();
    assert_eq!(refused.rx.recv().await, Some(WsMsg::Close(Some("no such stream".into()))));
}

/// A reply is often the last line, and the socket closes right behind it.
#[tokio::test]
async fn a_last_frame_sent_as_the_stream_closes_still_arrives() {
    let (seen_tx, mut seen_rx) = tokio::sync::mpsc::unbounded_channel::<WsMsg>();
    let c = EdgeClient::with_opener(vec![], Arc::new(move |_peer: &str, _wake: bool| {
        let (client_end, server_end) = tokio::io::duplex(1 << 16);
        let (cr, cw) = tokio::io::split(client_end);
        let (sr, sw) = tokio::io::split(server_end);
        let seen = seen_tx.clone();
        tokio::spawn(serve(sr, sw, move |_path: String| {
            let seen = seen.clone();
            async move {
                let (mine, theirs) = WsPipe::pair();
                let WsPipe { tx, mut rx } = theirs;
                tokio::spawn(async move {
                    let _hold_open = tx;
                    while let Some(m) = rx.recv().await {
                        let _ = seen.send(m);
                    }
                });
                Ok(mine)
            }
        }));
        Ok((Box::new(cr) as _, Box::new(cw) as _, None))
    }));
    // tokio's select picks at random, so one pass could pass by luck.
    for _ in 0..64 {
        let WsPipe { tx, rx } = c.open_ws("work", "/mesh/tunnel/ssh-arbiter.stable.sock", false).await.unwrap();
        tx.send(WsMsg::Text("verdict".into())).unwrap();
        tx.send(WsMsg::Close(None)).unwrap();
        drop(rx);
        let got = tokio::time::timeout(std::time::Duration::from_secs(5), seen_rx.recv()).await;
        assert_eq!(got, Ok(Some(WsMsg::Text("verdict".into()))), "the last frame was lost");
    }
}

#[tokio::test]
async fn an_unreachable_peer_fails_cleanly_and_the_next_open_retries() {
    let opens = Arc::new(AtomicUsize::new(0));
    let o = opens.clone();
    let c = EdgeClient::with_opener(vec![], Arc::new(move |_peer: &str, _wake: bool| {
        o.fetch_add(1, Ordering::SeqCst);
        // A link that closes at once, as an ssh to a sleeping node does.
        let (client_end, server_end) = tokio::io::duplex(64);
        drop(server_end);
        let (r, w) = tokio::io::split(client_end);
        Ok((Box::new(r) as _, Box::new(w) as _, None))
    }));
    for _ in 0..2 {
        let ended = match c.open_ws("asleep", "/hub/edge", false).await {
            Err(_) => true,
            Ok(mut p) => matches!(p.rx.recv().await, None | Some(WsMsg::Close(_))),
        };
        assert!(ended);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(opens.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn only_an_interactive_open_wakes_a_peer() {
    let woke = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = woke.clone();
    let c = EdgeClient::with_opener(vec!["shogun".into()], Arc::new(move |_peer: &str, wake: bool| {
        seen.lock().unwrap().push(wake);
        Err(std::io::Error::other("shelved"))
    }));
    assert!(c.open("shogun", "/hub/edge", false).await.is_err());
    assert!(c.open("shogun", "/mesh/tunnel/x.stable.sock", true).await.is_err());
    assert_eq!(*woke.lock().unwrap(), [false, true]);
}

#[test]
fn edges_name_the_peers_a_client_dials() {
    let edges = awm_trust::edges::EdgeList::parse(
        "nodes:\n  home: {role: desktop, managed: true}\n  work: {role: work}\n  old: {role: retiring}\n\
         edges:\n  home: {work: lan, old: lan}\n",
    )
    .unwrap();
    assert_eq!(EdgeClient::ssh("home", &edges).peers(), vec!["work".to_string()], "a retiring node is never dialed");
}
