#[path = "../src/document_images/sizing.rs"]
mod sizing;

use sizing::{PageSize, PixelSize, Sizing};

#[test]
fn preserves_the_ratio_of_rotated_and_mixed_pages() {
    assert_eq!(
        Sizing::LongEdge { pixels: 1920 }.output(PageSize {
            width: 540.0,
            height: 960.0
        }),
        Ok(PixelSize {
            width: 1080,
            height: 1920
        }),
    );
    assert_eq!(
        Sizing::Dpi { dpi: 150 }.output(PageSize {
            width: 595.28,
            height: 841.89
        }),
        Ok(PixelSize {
            width: 1240,
            height: 1754
        }),
    );
}

#[test]
fn custom_output_centers_an_undistorted_image() {
    let page = PageSize {
        width: 600.0,
        height: 900.0,
    };
    let sizing = Sizing::Canvas {
        width: 1920,
        height: 1080,
    };
    assert_eq!(
        sizing.output(page),
        Ok(PixelSize {
            width: 1920,
            height: 1080
        })
    );
    assert_eq!(
        sizing.content(page),
        Ok(PixelSize {
            width: 720,
            height: 1080
        })
    );
}

#[test]
fn rejects_excessive_output_dimensions() {
    let page = PageSize {
        width: 600.0,
        height: 900.0,
    };
    assert!(Sizing::Canvas {
        width: 16384,
        height: 16384
    }
    .output(page)
    .is_err());
    assert!(Sizing::Dpi { dpi: 0 }.output(page).is_err());
}
