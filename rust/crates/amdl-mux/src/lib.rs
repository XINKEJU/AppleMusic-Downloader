//! Native media decrypt and mux engine (ported from gamdl's `_ammuxer`).
//!
//! The original crate was a PyO3 extension; this is the same algorithm with
//! plain Rust signatures so the downloader can call it in-process.
//!
//! Entry points:
//! - [`decrypt_and_mux_hex`]: decrypt CENC/cbcs encrypted fMP4 with a raw
//!   content key and mux the final file in one call.
//! - [`decrypt_and_mux_native_key`]: decrypt dual-key FairPlay streams locally
//!   using the verified `(key, iv)` pair from macOS native-lite.
//! - [`decrypt_and_mux_wrapper`]: same, but FairPlay samples are decrypted via
//!   the wrapper v2 TCP protocol.
//! - [`mux::mux_decrypted_mp4_tracks`]: mux already-decrypted tracks.

pub mod decrypt;
pub mod error;
pub mod media;
pub mod mp4;
pub mod mux;
pub mod tags;

pub use decrypt::WrapperDecryptSession;
pub use error::{MuxError, MuxResult};
pub use media::{decrypt_and_mux_hex, decrypt_and_mux_native_key, decrypt_and_mux_wrapper};
pub use mux::mux_decrypted_mp4_tracks;
pub use tags::{apply_tags, build_ilst, read_tags, PictureFormat, RawTag, TagAtom, TagValue};
