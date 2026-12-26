//! Where a photo's faces and main subject are, from macOS' Vision framework.
//! Only photos that a film gate actually crops are analysed.

use objc2::rc::{autoreleasepool, Retained};
use objc2::AnyThread;
use objc2_foundation::{NSArray, NSData, NSDictionary};
use objc2_vision::{
    VNDetectFaceRectanglesRequest, VNDetectedObjectObservation, VNGenerateAttentionBasedSaliencyImageRequest, VNImageRequestHandler, VNRequest,
};

use crate::error::{Error, Result};
use crate::image::{encode_jpeg, RgbImage};

/// Long edge that is plenty for face detection and saliency.
pub const ANALYSIS_LONG_EDGE: u32 = 1280;

/// Region as fractions of the upright photo, origin top-left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Region {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Subject {
    pub faces: Vec<Region>,
    /// Point of interest: the dominant faces, else the most salient object.
    pub focus: Option<(f32, f32)>,
}

/// Analyse an upright sRGB image.
pub fn find_subject(img: &RgbImage) -> Result<Subject> {
    let jpeg = encode_jpeg(&img.pixels, img.width, img.height, 90, turbojpeg::Subsamp::Sub2x2)?;
    autoreleasepool(|_| {
        // SAFETY: plain Objective-C calls with valid, retained arguments; the
        // empty dictionary carries no options whose types could be wrong.
        unsafe {
            let handler = VNImageRequestHandler::initWithData_options(VNImageRequestHandler::alloc(), &NSData::with_bytes(&jpeg), &NSDictionary::new());
            let faces = VNDetectFaceRectanglesRequest::new();
            let salient = VNGenerateAttentionBasedSaliencyImageRequest::new();
            let as_request = |r: &VNRequest| -> Retained<VNRequest> { r.into() };
            let requests = NSArray::from_retained_slice(&[as_request(&faces), as_request(&salient)]);
            handler
                .performRequests_error(&requests)
                .map_err(|e| Error::InvalidInput(format!("subject detection failed: {}", e.localizedDescription())))?;

            let faces: Vec<Region> = faces.results().map(|r| r.iter().map(|o| region(&o)).collect()).unwrap_or_default();
            let object = salient
                .results()
                .and_then(|r| r.firstObject())
                .and_then(|o| o.salientObjects())
                .and_then(|objects| objects.iter().map(|o| region(&o)).max_by(|a, b| (a.w * a.h).total_cmp(&(b.w * b.h))));
            let focus = dominant_faces(&faces).or(object.map(|o| (o.x + o.w / 2.0, o.y + o.h / 2.0)));
            Ok(Subject { faces, focus })
        }
    })
}

/// Vision reports fractions with a bottom-left origin.
fn region(o: &VNDetectedObjectObservation) -> Region {
    // SAFETY: a getter on a live observation.
    let b = unsafe { o.boundingBox() };
    let (x, y, w, h) = (b.origin.x as f32, b.origin.y as f32, b.size.width as f32, b.size.height as f32);
    Region { x, y: 1.0 - y - h, w, h }
}

/// Area-weighted centre of the largest faces; bystanders are ignored.
fn dominant_faces(faces: &[Region]) -> Option<(f32, f32)> {
    let area = |f: &Region| f.w * f.h;
    let largest = faces.iter().map(area).fold(0.0, f32::max);
    let (mut x, mut y, mut total) = (0.0, 0.0, 0.0);
    for f in faces.iter().filter(|f| area(f) > 0.3 * largest) {
        let a = area(f);
        x += a * (f.x + f.w / 2.0);
        y += a * (f.y + f.h / 2.0);
        total += a;
    }
    (total > 0.0).then(|| (x / total, y / total))
}
