//! How the picture sits in the window: its shape, what is cut from it, how much closer it is.

/// Shapes a picture can be given; the first is its own.
pub const SHAPES: [(&str, Option<f32>); 7] = [("Cum e filmat", None), ("16:9", Some(16. / 9.)), ("4:3", Some(4. / 3.)), ("21:9", Some(21. / 9.)), ("2,35:1", Some(2.35)), ("5:4", Some(1.25)), ("1:1", Some(1.))];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cut {
    None,
    /// As the window is, so nothing is left black.
    Window,
    To(f32),
}
pub const CUTS: [(&str, Cut); 7] = [
    ("Nimic", Cut::None),
    ("Cât să umple fereastra", Cut::Window),
    ("16:9", Cut::To(16. / 9.)),
    ("4:3", Cut::To(4. / 3.)),
    ("1,85:1", Cut::To(1.85)),
    ("2,35:1", Cut::To(2.35)),
    ("2,39:1", Cut::To(2.39)),
];

pub const CLOSEST: f32 = 4.;
pub const FARTHEST: f32 = 0.25;

/// The part that is seen and the whole picture behind it, both in the middle of the window.
pub fn place(room: (f32, f32), picture: (f32, f32), shape: Option<f32>, cut: Cut, zoom: f32) -> ((f32, f32), (f32, f32)) {
    let (room_w, room_h) = (room.0.max(1.), room.1.max(1.));
    let whole = shape.unwrap_or(picture.0.max(1.) / picture.1.max(1.));
    let seen = match cut {
        Cut::None => whole,
        Cut::Window => room_w / room_h,
        Cut::To(r) => r,
    };
    // The part seen, as large as it fits.
    let k = (room_w / seen).min(room_h);
    let part = (seen * k * zoom, k * zoom);
    let all = if seen > whole { (part.0, part.0 / whole) } else { (part.1 * whole, part.1) };
    (part, all)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: ((f32, f32), (f32, f32)), b: ((f32, f32), (f32, f32))) {
        let d = (a.0.0 - b.0.0).abs() + (a.0.1 - b.0.1).abs() + (a.1.0 - b.1.0).abs() + (a.1.1 - b.1.1).abs();
        assert!(d < 0.1, "{a:?} {b:?}");
    }

    #[test]
    fn pictures_fit_the_window() {
        let film = (1920., 1080.);
        near(place((1600., 1000.), film, None, Cut::None, 1.), ((1600., 900.), (1600., 900.)));
        near(place((1600., 1000.), film, Some(4. / 3.), Cut::None, 1.), ((1333.33, 1000.), (1333.33, 1000.)));
        // The black bars of an old film kept in a wide one go out on both sides.
        near(place((1200., 900.), film, None, Cut::To(4. / 3.), 1.), ((1200., 900.), (1600., 900.)));
        near(place((2350., 1000.), film, None, Cut::To(2.35), 1.), ((2350., 1000.), (2350., 1321.87)));
        near(place((1000., 1000.), film, None, Cut::Window, 1.), ((1000., 1000.), (1777.77, 1000.)));
        near(place((1600., 900.), film, None, Cut::None, 2.), ((3200., 1800.), (3200., 1800.)));
    }
}
