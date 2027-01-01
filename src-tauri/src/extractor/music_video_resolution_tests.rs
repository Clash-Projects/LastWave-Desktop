use super::*;
use axum::{extract::OriginalUri, routing::post, Json};
use axum_server::tls_rustls::RustlsConfig;
use std::sync::Mutex;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const SOURCE_ID: &str = "sourcevid01";
const MATCH_ID: &str = "matchedmv01";

struct VideoFixture {
    api: InnerTubeMusicApi,
    requests: Arc<Mutex<Vec<(String, Value)>>>,
    server: axum_server::Handle<std::net::SocketAddr>,
    proxy: tokio::task::JoinHandle<()>,
}

impl Drop for VideoFixture {
    fn drop(&mut self) {
        self.server.shutdown();
        self.proxy.abort();
    }
}

impl VideoFixture {
    async fn start(
        source_type: Option<&'static str>,
        source_playable: bool,
        search_match: bool,
    ) -> Self {
        Self::with_types(source_type, source_type, source_playable, search_match).await
    }

    async fn with_types(
        metadata_type: Option<&'static str>,
        stream_type: Option<&'static str>,
        source_playable: bool,
        search_match: bool,
    ) -> Self {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&requests);
        let app = Router::new().fallback_service(post(
            move |OriginalUri(uri): OriginalUri, Json(body): Json<Value>| {
                let captured = Arc::clone(&captured);
                async move {
                    captured
                        .lock()
                        .unwrap()
                        .push((uri.path().to_string(), body.clone()));
                    if uri.path().ends_with("/search") {
                        return Json(if search_match {
                            json!({
                                "contents": {"videoRenderer": {
                                    "videoId": MATCH_ID,
                                    "title": {"simpleText": "Night Drive Official Music Video"},
                                    "ownerText": {"runs": [{"text": "Test Artist"}]},
                                    "lengthText": {"simpleText": "3:30"}
                                }}
                            })
                        } else {
                            json!({})
                        });
                    }
                    assert!(uri.path().ends_with("/player"), "unexpected request: {uri}");
                    let id = body["videoId"].as_str().unwrap();
                    let is_match = id == MATCH_ID;
                    assert!(is_match || id == SOURCE_ID, "unexpected video: {id}");
                    let mut details = json!({
                        "title": "Night Drive Official Music Video",
                        "author": "Test Artist"
                    });
                    if let Some(kind) = if is_match {
                        Some("MUSIC_VIDEO_TYPE_OMV")
                    } else if body["context"]["client"]["clientName"] == "WEB_REMIX" {
                        metadata_type
                    } else {
                        stream_type
                    } {
                        details["musicVideoType"] = json!(kind);
                    }
                    let streaming = if is_match || source_playable {
                        json!({"adaptiveFormats": [{
                            "itag": 136,
                            "mimeType": "video/mp4; codecs=\"avc1.4d401f\"",
                            "height": 720,
                            "bitrate": 2_000_000,
                            "url": format!("https://video.test/{id}.mp4")
                        }]})
                    } else {
                        json!({})
                    };
                    Json(json!({
                        "playabilityStatus": {"status": "OK"},
                        "videoDetails": details,
                        "streamingData": streaming
                    }))
                }
            },
        ));

        // Route the real HTTPS API requests through a local CONNECT proxy. Neither
        // metadata lookup nor stream resolution can reach an external service.
        let rcgen::CertifiedKey { cert, signing_key } = rcgen::generate_simple_self_signed(vec![
            "music.youtube.com".into(),
            "www.youtube.com".into(),
        ])
        .unwrap();
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.der().clone()],
            rustls::pki_types::PrivatePkcs8KeyDer::from(signing_key.serialize_der()).into(),
        )
        .unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let server = axum_server::Handle::new();
        let https =
            axum_server::from_tcp_rustls(listener, RustlsConfig::from_config(Arc::new(config)))
                .unwrap()
                .handle(server.clone());
        tokio::spawn(async move { https.serve(app.into_make_service()).await.unwrap() });

        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_address = proxy_listener.local_addr().unwrap();
        let proxy = tokio::spawn(async move {
            loop {
                let (socket, _) = proxy_listener.accept().await.unwrap();
                tokio::spawn(async move {
                    let mut reader = BufReader::new(socket);
                    let mut line = String::new();
                    reader.read_line(&mut line).await.unwrap();
                    assert!(line.starts_with("CONNECT "));
                    loop {
                        line.clear();
                        if reader.read_line(&mut line).await.unwrap() == 0 {
                            return;
                        }
                        if line == "\r\n" {
                            break;
                        }
                    }
                    let mut socket = reader.into_inner();
                    let mut upstream = tokio::net::TcpStream::connect(address).await.unwrap();
                    socket
                        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                        .await
                        .unwrap();
                    let _ = tokio::io::copy_bidirectional(&mut socket, &mut upstream).await;
                });
            }
        });
        let client = Client::builder()
            .proxy(reqwest::Proxy::all(format!("http://{proxy_address}")).unwrap())
            .add_root_certificate(reqwest::Certificate::from_der(cert.der()).unwrap())
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap();
        let api = InnerTubeMusicApi::new(client, Arc::new(SecureStore::in_memory()), None);
        api.web_config.write().unwrap().initialized = true;
        Self {
            api,
            requests,
            server,
            proxy,
        }
    }

    async fn resolve(&self, title: Option<&str>) -> Vec<MusicVideoStream> {
        tokio::time::timeout(
            Duration::from_secs(5),
            self.api.resolve_music_video_for_track(
                SOURCE_ID,
                title,
                Some("Test Artist"),
                Some(210),
            ),
        )
        .await
        .expect("local resolver must finish without external requests")
    }

    fn stream_requests(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(path, body)| {
                path.ends_with("/player") && body["context"]["client"]["clientName"] != "WEB_REMIX"
            })
            .map(|(_, body)| body["videoId"].as_str().unwrap().to_string())
            .collect()
    }
}

#[tokio::test]
async fn music_video_resolves_source_when_type_metadata_is_missing_and_search_is_empty() {
    let fixture = VideoFixture::start(None, true, false).await;
    let streams = fixture.resolve(Some("Night Drive")).await;
    assert_eq!(
        streams.len(),
        1,
        "a playable source must not become music video not found"
    );
    assert_eq!(
        streams[0].url,
        format!("https://video.test/{SOURCE_ID}.mp4")
    );
    assert_eq!(fixture.stream_requests(), [SOURCE_ID]);
}

#[tokio::test]
async fn music_video_resolves_ugc_source_when_search_is_empty() {
    let fixture = VideoFixture::start(Some("MUSIC_VIDEO_TYPE_UGC"), true, false).await;
    let streams = fixture.resolve(Some("Night Drive")).await;
    assert_eq!(
        streams.len(),
        1,
        "a selected user-uploaded video must remain playable"
    );
    assert_eq!(
        streams[0].url,
        format!("https://video.test/{SOURCE_ID}.mp4")
    );
    assert_eq!(fixture.stream_requests(), [SOURCE_ID]);
}

#[tokio::test]
async fn music_video_resolves_omv_source_without_search() {
    let fixture = VideoFixture::start(Some("MUSIC_VIDEO_TYPE_OMV"), true, false).await;
    let streams = fixture.resolve(Some("Night Drive")).await;
    assert_eq!(streams.len(), 1);
    assert_eq!(fixture.stream_requests(), [SOURCE_ID]);
    assert!(fixture
        .requests
        .lock()
        .unwrap()
        .iter()
        .all(|(path, _)| !path.ends_with("/search")));
}

#[tokio::test]
async fn music_video_uses_search_match_for_atv_instead_of_the_album_art_stream() {
    let fixture = VideoFixture::start(Some("MUSIC_VIDEO_TYPE_ATV"), true, true).await;
    let streams = fixture.resolve(Some("Night Drive")).await;
    assert_eq!(streams.len(), 1);
    assert_eq!(streams[0].url, format!("https://video.test/{MATCH_ID}.mp4"));
    assert!(!fixture.stream_requests().iter().any(|id| id == SOURCE_ID));
}

#[tokio::test]
async fn music_video_preserves_not_found_for_atv_without_a_search_match() {
    let fixture = VideoFixture::start(Some("MUSIC_VIDEO_TYPE_ATV"), true, false).await;
    assert!(fixture.resolve(Some("Night Drive")).await.is_empty());
    assert!(fixture.stream_requests().is_empty());
}

#[tokio::test]
async fn music_video_without_title_still_resolves_the_source() {
    let fixture = VideoFixture::start(None, true, false).await;
    let streams = fixture.resolve(None).await;
    assert_eq!(streams.len(), 1);
    assert_eq!(fixture.stream_requests(), [SOURCE_ID]);
}

#[tokio::test]
async fn music_video_falls_back_to_search_when_source_streams_are_unavailable() {
    let fixture = VideoFixture::start(Some("MUSIC_VIDEO_TYPE_UGC"), false, true).await;
    let streams = fixture.resolve(Some("Night Drive")).await;
    assert_eq!(streams.len(), 1);
    assert_eq!(streams[0].url, format!("https://video.test/{MATCH_ID}.mp4"));
}

#[tokio::test]
async fn music_video_rejects_atv_reported_by_stream_client_after_missing_type_metadata() {
    let fixture = VideoFixture::with_types(None, Some("MUSIC_VIDEO_TYPE_ATV"), true, true).await;
    let streams = fixture.resolve(Some("Night Drive")).await;
    assert_eq!(streams.len(), 1);
    assert_eq!(streams[0].url, format!("https://video.test/{MATCH_ID}.mp4"));
}

#[tokio::test]
async fn music_video_without_title_rejects_atv_reported_by_stream_client() {
    let fixture = VideoFixture::start(Some("MUSIC_VIDEO_TYPE_ATV"), true, false).await;
    assert!(fixture.resolve(None).await.is_empty());
}
