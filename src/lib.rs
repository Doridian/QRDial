//! QRDial — a QR code split into a fixed outer ring (finders, format/version info)
//! and a rotatable inner disk. Each 90° position of the disk relative to the ring
//! decodes to a different message. All positions are solved jointly as one
//! GF(2) linear system, so every state is a fully valid code.

pub mod design;
pub mod gf2;
pub mod plan;
pub mod qr;

pub use design::{decode, solve, Anatomy, Event, Gray, Options, Seam, Shape, Solved, SvgStyle};
pub use qr::Ecl;
