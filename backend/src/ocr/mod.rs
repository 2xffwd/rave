//! Built-in OCR for the search index (issue #98). The inputs, decoded in
//! Rust to grey pages: images (`decode`) and the scanned pages of PDFs
//! (`pdf`). The worker that reads them with Tesseract follows.
#![allow(dead_code)]

pub mod decode;
pub mod gray;
pub mod pdf;
