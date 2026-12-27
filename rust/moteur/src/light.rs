//! Choix des images utiles. L'émetteur infrarouge n'éclaire qu'une image sur deux : l'autre, noire la nuit, montre la
//! lumière du jour. Elle est retirée de l'image éclairée et n'est jamais analysée. Une caméra sans alternance donne ses
//! images telles quelles.
use crate::image::Gray;

/// Mémoire du tri, d'une image à la suivante.
#[derive(Default)]
pub struct Light {
    last: Option<(Gray, f64)>,
    last_gap: f64,
    alternating: u32,
    empty: u32,
    dark: u32,
    shut: u32,
    blocked: bool,
}

/// Image sans détail : objectif couvert. Une scène normale donne un détail d'environ 4,6 pour 43 de luminosité.
fn featureless(image: &Gray, mean: f64) -> bool {
    let detail = image.detail();
    detail < 0.03 * mean || (mean < 6.0 && detail < 0.8)
}

impl Light {
    /// Clapet fermé ou objectif couvert.
    pub fn blocked(&self) -> bool {
        self.blocked
    }

    /// Tient compte de l'indicateur matériel du clapet, à chaque image reçue ou perdue.
    pub fn shutter(&mut self, closed: bool) {
        self.shut = if closed { self.shut + 1 } else { 0 };
        self.blocked |= self.shut >= 4; // confirmé sur 0,25 s, sans image nette entre-temps
    }

    /// Reçoit une image ; rend celle à analyser, s'il y en a une.
    pub fn next(&mut self, image: Gray) -> Option<Gray> {
        let mean = image.mean();
        let before = self.last.replace((image.clone(), mean));
        let gap = before.as_ref().map_or(0.0, |b| mean - b.1);
        let margin = 2.0 + 0.03 * mean;
        let last_gap = std::mem::replace(&mut self.last_gap, gap);
        if mean <= 1.0 {
            self.dark += 1;
            self.blocked |= self.dark >= 15; // 1 s sans aucune image éclairée
            return None;
        }
        self.dark = 0;
        if gap < -margin && last_gap > margin {
            self.alternating = 4;
            return None;
        }
        let ambient = before.filter(|b| gap > margin && (last_gap < -margin || b.1 <= 1.0));
        let out = if let Some((before, _)) = ambient {
            self.alternating = 4;
            image.minus(&before)
        } else if self.alternating > 0 {
            self.alternating -= 1; // image perdue par la caméra : impossible de savoir si elle est éclairée
            return None;
        } else {
            image.clone()
        };
        if featureless(&image, mean) {
            self.empty += 1;
        } else {
            (self.empty, self.shut) = (0, 0); // une image nette prime sur l'indicateur
        }
        self.blocked |= self.empty >= 6; // 0,8 s d'images sans détail
        (!self.blocked).then_some(out)
    }
}
