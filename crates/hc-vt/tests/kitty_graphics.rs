//! Kitty graphics through real protocol sequences: placement enumeration,
//! image bytes, chunked payloads, virtual and standalone placements, deletes,
//! alternate-screen storage, cell pixel geometry and PNG decoding.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use hc_vt::Vt;
use hc_vt::kitty::{ImageFormat, KittyError, SourceRect};

fn vt() -> Vt {
    Vt::new(20, 6, 0)
}

fn b64(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

/// 2x2 RGB pixels in row-major order.
const RGB_2X2: [u8; 12] = [255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0];

#[test]
fn kitty_direct_rgb_transmit_yields_a_placement_and_owned_bytes() {
    let mut t = vt();
    t.feed(
        format!(
            "\x1b_Ga=T,f=24,s=2,v=2,c=2,r=2,i=1,q=2;{}\x1b\\",
            b64(&RGB_2X2)
        )
        .as_bytes(),
    );

    let snapshot = t.placements().unwrap();
    assert_ne!(snapshot.generation, 0);
    assert_eq!(snapshot.placements.len(), 1);
    let placement = snapshot.placements[0];
    assert_eq!(placement.image_id, 1);
    assert!(!placement.is_virtual);
    assert_eq!((placement.columns, placement.rows), (2, 2));
    assert_eq!(
        placement.source,
        SourceRect {
            x: 0,
            y: 0,
            width: 2,
            height: 2,
        }
    );
    assert_eq!(placement.viewport_pos, Some((0, 0)));
    assert_eq!(placement.z_index, 0);
    assert_eq!((placement.x_offset, placement.y_offset), (0, 0));

    let image = t.image(1).unwrap();
    assert_eq!(image.format, ImageFormat::Rgb);
    assert_eq!((image.width, image.height), (2, 2));
    assert_eq!(image.bytes, RGB_2X2);
    assert_ne!(image.generation, 0);
    assert_eq!(image.generation, t.image_generation(1).unwrap());
}

#[test]
fn kitty_chunked_transmit_completes_the_image_and_advances_generation() {
    let mut t = vt();
    let encoded = b64(&RGB_2X2);
    let split = encoded.len() / 2;
    t.feed(
        format!(
            "\x1b_Ga=T,f=24,s=2,v=2,c=1,r=1,i=2,q=2,m=1;{}\x1b\\",
            &encoded[..split]
        )
        .as_bytes(),
    );
    let before = t.placements().unwrap().generation;
    assert!(t.image(2).is_err(), "incomplete payload has no image yet");

    t.feed(format!("\x1b_Gm=0;{}\x1b\\", &encoded[split..]).as_bytes());
    let completed = t.placements().unwrap();
    assert!(completed.generation > before);
    assert_eq!(completed.placements.len(), 1);
    assert_eq!(completed.placements[0].image_id, 2);
    assert_eq!(t.image(2).unwrap().bytes, RGB_2X2);
}

#[test]
fn kitty_standalone_placement_follows_a_transmit_only_image() {
    let mut t = vt();
    t.feed(format!("\x1b_Ga=t,f=24,s=2,v=2,i=3,q=2;{}\x1b\\", b64(&RGB_2X2)).as_bytes());
    assert!(t.placements().unwrap().placements.is_empty());

    t.feed(b"\x1b_Ga=p,i=3,p=7,c=3,r=1\x1b\\");
    let snapshot = t.placements().unwrap();
    assert_eq!(snapshot.placements.len(), 1);
    let placement = snapshot.placements[0];
    assert_eq!(placement.image_id, 3);
    assert_eq!(placement.placement_id, 7);
    assert_eq!((placement.columns, placement.rows), (3, 1));
    assert_eq!(placement.viewport_pos, Some((0, 0)));
}

#[test]
fn kitty_virtual_placement_is_flagged_and_has_no_viewport_position() {
    let mut t = vt();
    t.feed(format!("\x1b_Ga=t,f=24,s=2,v=2,i=4,q=2;{}\x1b\\", b64(&RGB_2X2)).as_bytes());
    t.feed(b"\x1b_Ga=p,i=4,U=1,c=2,r=2\x1b\\");

    let snapshot = t.placements().unwrap();
    assert_eq!(snapshot.placements.len(), 1);
    let placement = snapshot.placements[0];
    assert!(placement.is_virtual);
    assert_eq!(placement.viewport_pos, None);
}

#[test]
fn kitty_deleting_an_image_removes_its_placement() {
    let mut t = vt();
    t.feed(
        format!(
            "\x1b_Ga=T,f=24,s=2,v=2,c=1,r=1,i=5,q=2;{}\x1b\\",
            b64(&RGB_2X2)
        )
        .as_bytes(),
    );
    assert_eq!(t.placements().unwrap().placements.len(), 1);

    t.feed(b"\x1b_Ga=d,d=i,i=5\x1b\\");
    assert!(t.placements().unwrap().placements.is_empty());
}

#[test]
fn kitty_alternate_screen_storage_is_independent_of_the_main_screen() {
    let mut t = vt();
    t.feed(
        format!(
            "\x1b_Ga=T,f=24,s=2,v=2,c=1,r=1,i=6,q=2;{}\x1b\\",
            b64(&RGB_2X2)
        )
        .as_bytes(),
    );
    assert_eq!(t.placements().unwrap().placements[0].image_id, 6);

    t.feed(b"\x1b[?1049h");
    assert!(t.alt_screen().unwrap());
    t.feed(
        format!(
            "\x1b_Ga=T,f=24,s=2,v=2,c=1,r=1,i=7,q=2;{}\x1b\\",
            b64(&RGB_2X2)
        )
        .as_bytes(),
    );
    let alt = t.placements().unwrap();
    assert_eq!(alt.placements.len(), 1);
    assert_eq!(alt.placements[0].image_id, 7);
    assert_eq!(t.image(6).unwrap_err(), KittyError::Invalid);

    t.feed(b"\x1b[?1049l");
    assert!(!t.alt_screen().unwrap());
    let main = t.placements().unwrap();
    assert_eq!(main.placements.len(), 1);
    assert_eq!(main.placements[0].image_id, 6);
    assert_eq!(t.image(7).unwrap_err(), KittyError::Invalid);
}

#[test]
fn kitty_cell_pixel_size_drives_placement_pixels_and_xtwinops_together() {
    let mut t = vt();
    t.feed(
        format!(
            "\x1b_Ga=T,f=24,s=2,v=2,c=2,r=2,i=8,q=2;{}\x1b\\",
            b64(&RGB_2X2)
        )
        .as_bytes(),
    );
    let before = t.placements().unwrap().placements[0];
    assert_eq!(before.pixel_size, (0, 0));

    t.feed(b"\x1b[16t");
    assert_eq!(t.take_replies().unwrap(), b"\x1b[6;20;10t");

    t.set_cell_px(12, 24);
    let after = t.placements().unwrap().placements[0];
    assert_eq!(after.pixel_size, (24, 48));
    assert_eq!(t.cell_px(), (12, 24));

    t.feed(b"\x1b[16t");
    assert_eq!(t.take_replies().unwrap(), b"\x1b[6;24;12t");

    t.set_cell_px(10, 20);
    let resized = t.placements().unwrap().placements[0];
    assert_eq!(resized.pixel_size, (20, 40));
    t.feed(b"\x1b[16t");
    assert_eq!(t.take_replies().unwrap(), b"\x1b[6;20;10t");
}

#[test]
fn kitty_png_payload_is_decoded_to_rgba8() {
    let pixels: [u8; 16] = [
        255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
    ];
    let mut png_bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png_bytes, 2, 2);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&pixels).unwrap();
    }
    let encoded = b64(&png_bytes);
    // Each chunk is a standalone base64 string, so split on a 4-byte boundary.
    let split = (encoded.len() / 8) * 4;

    let mut t = vt();
    t.feed(format!("\x1b_Ga=T,f=100,i=9,q=2,m=1;{}\x1b\\", &encoded[..split]).as_bytes());
    t.feed(format!("\x1b_Gm=0;{}\x1b\\", &encoded[split..]).as_bytes());

    let snapshot = t.placements().unwrap();
    assert_eq!(snapshot.placements.len(), 1);
    assert_eq!(snapshot.placements[0].image_id, 9);

    let image = t.image(9).unwrap();
    assert_eq!(image.format, ImageFormat::Rgba);
    assert_eq!((image.width, image.height), (2, 2));
    assert_eq!(image.bytes.len(), 16);
    assert_eq!(image.bytes, pixels);
    assert_ne!(image.generation, 0);
    assert_eq!(image.generation, t.image_generation(9).unwrap());
}
