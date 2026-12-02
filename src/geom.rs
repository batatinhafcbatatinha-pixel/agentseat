//! Shared geometry types.
use serde::{Deserialize, Serialize};

/// A rectangle in physical pixels: origin plus size.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}
