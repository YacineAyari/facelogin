//! Caméra et analyse d'image. Ce programme ne connaît ni les visages enregistrés, ni la clé, ni les mots de passe : il
//! décrit chaque image, et c'est le service qui compare et décide.
#![deny(unsafe_code)]

pub mod analyse;
pub mod camera;
pub mod geometry;
pub mod image;
pub mod light;
#[allow(unsafe_code, missing_docs)]
mod v4l2;
