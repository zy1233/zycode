//! A server on this computer plays Google: no test calls the real one or costs money.

use std::io::Cursor;
use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use zycode_protocol::{
    AvatarFaceManifest, AvatarMediaKind, AvatarMood, import_avatar_media_file, load_avatar_face,
};

use super::*;

const KEY: &str = "AIza-test-key-0123456789";
const CLIP: &[u8] = b"\x00\x00\x00\x18ftypmp42 the clip";
const QUALITY: ClipQuality = ClipQuality::ALL[0];

/// Answers one request, and gives back its head (in lower case) and its body.
async fn google(answer: String) -> (String, JoinHandle<(String, Value)>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!(
        "http://{}/v1beta/interactions",
        listener.local_addr().unwrap()
    );
    let served = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut raw = Vec::new();
        loop {
            let mut part = vec![0; 64 * 1024];
            let size = socket.read(&mut part).await.unwrap();
            raw.extend_from_slice(&part[..size]);
            let Some(end) = raw.windows(4).position(|four| four == b"\r\n\r\n") else {
                continue;
            };
            let head = String::from_utf8_lossy(&raw[..end]).to_lowercase();
            let length = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .map_or(0, |size| size.parse::<usize>().unwrap());
            if raw.len() >= end + 4 + length {
                socket.write_all(answer.as_bytes()).await.unwrap();
                let body = serde_json::from_slice(&raw[end + 4..]).unwrap();
                return (head, body);
            }
        }
    });
    (endpoint, served)
}

fn http(status: &str, body: &Value) -> String {
    let body = body.to_string();
    let length = body.len();
    format!("HTTP/1.1 {status}\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n{body}")
}

fn answer_with(content: Value) -> String {
    let steps = json!([{"type": "thought"}, {"type": "model_output", "content": content}]);
    http("200 OK", &json!({"status": "completed", "steps": steps}))
}

fn clip_answer() -> String {
    answer_with(json!([
        {"type": "text", "text": "Here it is."},
        {"type": "video", "mime_type": "video/mp4", "data": STANDARD.encode(CLIP)},
    ]))
}

fn write_picture(path: &Path, width: u32, height: u32) {
    // Red on the left half, blue on the right half, and clear in the top left corner.
    let picture = RgbaImage::from_fn(width, height, |x, y| match (x, y) {
        (0..10, 0..10) => Rgba([0, 0, 0, 0]),
        _ if x < width / 2 => Rgba([200, 0, 0, 255]),
        _ => Rgba([0, 0, 200, 255]),
    });
    picture.save(path).unwrap();
}

/// A home with a key for clips and one avatar with a picture.
fn home_with_avatar() -> (tempfile::TempDir, AvatarFaceManifest) {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join("local.env"),
        format!("{OWN_KEY_ENV}={KEY}\n"),
    )
    .unwrap();
    std::fs::write(
        home.path().join("agent.toml"),
        "[avatar]\nclip_key = \"own\"\n",
    )
    .unwrap();
    let source = home.path().join("cat.png");
    write_picture(&source, 100, 100);
    let face =
        import_avatar_media_file(home.path(), &source, None, AvatarMood::Idle, None).unwrap();
    (home, face)
}

async fn fails_with(answer: String) -> String {
    let (home, face) = home_with_avatar();
    let (endpoint, _served) = google(answer).await;
    let error = generate_clip_at(&endpoint, home.path(), &face.id, AvatarMood::Done, QUALITY)
        .await
        .unwrap_err();
    assert_eq!(
        load_avatar_face(home.path(), &face.id).unwrap().unwrap(),
        face,
        "a request without a clip changes nothing"
    );
    let text = error.to_string();
    assert!(!text.contains(KEY), "{text}");
    text
}

#[tokio::test]
async fn one_press_is_one_request_with_the_picture_and_a_fixed_text() {
    let (home, face) = home_with_avatar();
    let (endpoint, served) = google(clip_answer()).await;
    let after = generate_clip_at(&endpoint, home.path(), &face.id, AvatarMood::Done, QUALITY)
        .await
        .unwrap();

    let (head, body) = served.await.unwrap();
    assert!(head.starts_with("post /v1beta/interactions "), "{head}");
    assert!(head.contains(&format!("x-goog-api-key: {}", KEY.to_lowercase())));
    assert!(!body.to_string().contains(KEY));
    assert_eq!(body["model"], "gemini-omni-1.2-flash");
    assert_eq!(body["store"], false);
    assert_eq!(
        body["response_format"],
        json!({"type": "video", "duration": "3s", "resolution": "360p", "aspect_ratio": "16:9", "delivery": "inline"})
    );
    let input = body["input"].as_array().unwrap();
    assert_eq!(input.len(), 3);
    assert_eq!(input[0], input[1], "the clip ends as it starts");
    let sent = STANDARD.decode(input[0]["data"].as_str().unwrap()).unwrap();
    let sent = image::load_from_memory_with_format(&sent, ImageFormat::Jpeg).unwrap();
    assert_eq!((sent.width(), sent.height()), (1280, 720));
    let text = input[2]["text"].as_str().unwrap();
    assert!(!text.contains(&face.name) && !text.contains("cat.png"));

    let asset = &after.moods["done"];
    assert_eq!(asset.media_kind, AvatarMediaKind::Video);
    let dir = zycode_protocol::avatar_face_dir(home.path(), &face.id).unwrap();
    assert_eq!(std::fs::read(dir.join(&asset.file_name)).unwrap(), CLIP);
    assert_eq!(after.moods["idle"], face.moods["idle"]);
}

#[tokio::test]
async fn each_answer_without_a_clip_says_why() {
    let error = |code: &str, message: &str| json!({"error": {"code": code, "message": message}});
    let cases = [
        (
            "401 Unauthorized",
            error("authentication", &format!("bad key {KEY}")),
            "key_rejected: HTTP 401 authentication: bad key [key]",
        ),
        (
            // The older form of an error has a number as its code.
            "400 Bad Request",
            json!({"error": {"code": 400, "message": "API key not valid."}}),
            "key_rejected: HTTP 400: API key not valid.",
        ),
        (
            "402 Payment Required",
            error("payment_required", "No credit."),
            "payment: HTTP 402 payment_required: No credit.",
        ),
        (
            "429 Too Many Requests",
            error("quota_exceeded", "Daily quota."),
            "quota: HTTP 429 quota_exceeded: Daily quota.",
        ),
        (
            "400 Bad Request",
            error("safety", "Input blocked:\n a person"),
            "blocked: HTTP 400 safety: Input blocked: a person",
        ),
        (
            "404 Not Found",
            error("model_not_found", "No such model."),
            "provider: HTTP 404 model_not_found: No such model.",
        ),
        (
            "500 Internal Server Error",
            Value::Null,
            "provider: HTTP 500",
        ),
    ];
    for (status, body, expected) in cases {
        assert_eq!(fails_with(http(status, &body)).await, expected);
    }
    let text = json!([{"type": "text", "text": "I cannot do that."}]);
    assert_eq!(
        fails_with(answer_with(text)).await,
        "no_clip: the answer (completed) has no clip. I cannot do that."
    );
    let no_mp4 = json!([{"type": "video", "data": STANDARD.encode("<html>not a clip</html>")}]);
    assert!(
        fails_with(answer_with(no_mp4))
            .await
            .starts_with("no_clip:")
    );
    let closed = fails_with(String::new()).await;
    assert!(closed.starts_with("network:"), "{closed}");
    assert!(!closed.contains("127.0.0.1"), "{closed}");
}

#[tokio::test]
async fn the_key_does_not_follow_a_redirect() {
    let (other, mut never) = google(clip_answer()).await;
    let moved = format!("HTTP/1.1 307 Moved\r\nlocation: {other}\r\ncontent-length: 0\r\n\r\n");
    assert_eq!(fails_with(moved).await, "provider: HTTP 307");
    let waited = tokio::time::timeout(std::time::Duration::from_millis(100), &mut never).await;
    assert!(waited.is_err(), "the other server got a request");
    never.abort();
}

#[tokio::test]
async fn no_request_goes_out_without_a_chosen_key_or_a_picture() {
    let nowhere = "http://127.0.0.1:9/";
    let (home, face) = home_with_avatar();
    // A key that is there is not enough: the user has to choose it.
    std::fs::write(home.path().join("agent.toml"), "").unwrap();
    std::fs::write(
        home.path().join("local.env"),
        format!("{CHAT_KEY_ENV}={KEY}\n"),
    )
    .unwrap();
    let failed = |id: String| {
        let home = home.path();
        async move {
            generate_clip_at(nowhere, home, &id, AvatarMood::Idle, QUALITY)
                .await
                .unwrap_err()
                .code()
        }
    };
    assert_eq!(failed(face.id.clone()).await, "no_key");
    std::fs::write(
        home.path().join("agent.toml"),
        "[avatar]\nclip_key = \"chat\"\n",
    )
    .unwrap();
    assert_eq!(failed("custom-gone".to_owned()).await, "no_picture");
    assert_eq!(failed(face.id).await, "network", "now it would ask");
}

#[test]
fn the_state_of_the_key_never_has_its_value() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    assert_eq!(key_state(path).chosen, "");
    assert!(choose_key(path, Some(KeyChoice::Own), Some(" ")).is_err());

    std::fs::write(path.join("local.env"), format!("{CHAT_KEY_ENV}={KEY}\n")).unwrap();
    let state = key_state(path);
    assert_eq!((state.chosen, state.chat_available), ("", true));
    let state = choose_key(path, Some(KeyChoice::Chat), None).unwrap();
    assert_eq!(state.chosen, "chat");
    assert!(!serde_json::to_string(&state).unwrap().contains(KEY));

    // "Stop using" leaves the key of the chat model where it is.
    let state = choose_key(path, None, None).unwrap();
    assert_eq!((state.chosen, state.chat_available), ("", true));
    assert!(key::chosen_key(path).is_none());
}

#[test]
fn the_middle_of_the_picture_is_the_middle_of_the_clip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wide.png");
    write_picture(&path, 300, 100);
    let sent = image::load_from_memory(&picture::prepare(&path).unwrap()).unwrap();
    let sent = sent.to_rgb8();
    // The middle square (100 wide) has the border of the two colors in its middle.
    let red = |x: u32| sent.get_pixel(x, 360).0[0] > 150;
    assert!(red(5) && red(620) && !red(660) && !red(1275));

    let path = dir.path().join("clear.png");
    write_picture(&path, 100, 100);
    let sent = image::load_from_memory(&picture::prepare(&path).unwrap()).unwrap();
    let corner = sent.to_rgb8().get_pixel(300, 20).0;
    assert!(corner.iter().all(|value| *value > 220), "{corner:?}");

    std::fs::write(&path, b"\x89PNG\r\n\x1a\nbroken").unwrap();
    assert_eq!(picture::prepare(&path).unwrap_err().code(), "picture");
}

/// A photo of a phone is stored on its side and says so in its metadata, next to the place.
#[test]
fn a_photo_goes_out_upright_and_without_its_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("photo.jpg");
    let half = RgbaImage::from_fn(200, 200, |x, _| {
        let side = if x < 100 { [200, 0, 0] } else { [0, 0, 200] };
        Rgba([side[0], side[1], side[2], 255])
    });
    let mut jpeg = Cursor::new(Vec::new());
    DynamicImage::from(half)
        .to_rgb8()
        .write_to(&mut jpeg, ImageFormat::Jpeg)
        .unwrap();
    // Orientation 6: turn it by 90 degrees to the right. The left side goes to the top.
    let mut exif = b"\xFF\xE1\x00\x2AExif\0\0MM\0\x2A\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0GPS-place".to_vec();
    let length = u16::try_from(exif.len() - 2).unwrap().to_be_bytes();
    exif[2..4].copy_from_slice(&length);
    let jpeg = jpeg.into_inner();
    std::fs::write(&path, [&jpeg[..2], &exif, &jpeg[2..]].concat()).unwrap();

    let sent = picture::prepare(&path).unwrap();
    assert!(!sent.windows(9).any(|part| part == b"GPS-place"));
    let sent = image::load_from_memory(&sent).unwrap().to_rgb8();
    assert!(sent.get_pixel(640, 100).0[0] > 150, "red is at the top");
    assert!(sent.get_pixel(640, 620).0[2] > 150, "blue is at the bottom");
}
