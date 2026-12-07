//! The system clipboard on a worker thread, plus OSC 52 so copies also reach the terminal's
//! clipboard (for example over SSH).

use std::sync::mpsc::{self, Sender};
use std::thread;

enum Request {
    Set(String),
    Get,
}

pub struct Clipboard {
    tx: Sender<Request>,
}

impl Clipboard {
    /// `reply` receives the result of every `get`, `None` when the clipboard is unavailable.
    pub fn spawn(reply: impl Fn(Option<String>) + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();

        thread::spawn(move || {
            // Lives as long as the app: on X11 the owner must stay alive to serve pastes.
            let mut clipboard = arboard::Clipboard::new().ok();

            for request in rx {
                match request {
                    Request::Set(text) => {
                        if let Some(c) = clipboard.as_mut() {
                            let _ = c.set_text(text);
                        }
                    }
                    Request::Get => reply(clipboard.as_mut().and_then(|c| c.get_text().ok())),
                }
            }
        });

        Self { tx }
    }

    pub fn set(&self, text: String) {
        let _ = self.tx.send(Request::Set(text));
    }

    pub fn get(&self) {
        let _ = self.tx.send(Request::Get);
    }
}

/// Terminals commonly drop larger OSC 52 payloads.
const OSC52_LIMIT: usize = 100_000;

/// The OSC 52 sequence that sets the terminal's clipboard, or nothing for large text.
pub fn osc52(text: &str) -> Option<String> {
    (text.len() <= OSC52_LIMIT).then(|| format!("\x1b]52;c;{}\x07", base64(text.as_bytes())))
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);

    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));

        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_table() {
        let cases = [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foobar", "Zm9vYmFy"),
            ("é", "w6k="),
        ];

        for (input, expected) in cases {
            assert_eq!(base64(input.as_bytes()), expected, "{input}");
        }

        assert_eq!(osc52("hi").as_deref(), Some("\x1b]52;c;aGk=\x07"));

        assert!(osc52(&"x".repeat(OSC52_LIMIT + 1)).is_none());
    }
}
