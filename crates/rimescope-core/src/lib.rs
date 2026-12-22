//! Data shared between importers and renderers.
pub mod geometry;
pub mod gps;
pub struct IndexedCamera {
    pub id: u32,
    pub name: String,
    pub model: String,
    pub center: [f64; 3],
    pub axes: [[f64; 3]; 3],
}
#[derive(Default)]
pub struct Scene {
    pub held: Vec<HeldPoint>,
    pub eye_jpeg: Vec<[Vec<u8>; 2]>,
    pub eye_scale: Option<[[f32; 2]; 2]>,
    pub observations: std::collections::BTreeMap<(i64, u8), Vec<Residual>>,
    pub cameras: Vec<IndexedCamera>,
    pub colors: Vec<[u8; 3]>,
    pub erp: geometry::Panorama,
    pub video_ns: Vec<i64>,
    pub preview: Vec<Vec<u8>>,
    pub clock: String,
    pub poses: Vec<Pose>,
    pub frames: Vec<Frame>,
    pub gaussians: Option<Vec<u8>>,
    pub landmarks: Vec<[f64; 3]>,
}

pub struct HeldPoint {
    pub frame: i64,
    pub eye: u8,
    pub track: u32,
    pub observed: [f32; 2],
    pub predicted: Option<[f32; 2]>,
    pub xyz: Option<[f64; 3]>,
    pub parallax_deg: Option<f64>,
    pub error_deg: Option<f64>,
    /// Angle of the final observed ray from its physical optical axis.
    pub incidence_deg: Option<f64>,
    pub first_row: f64,
    pub support: u32,
    pub row_delta_us: f64,
}
impl HeldPoint {
    pub fn pixel_error(&self) -> Option<f32> {
        self.predicted
            .map(|p| (p[0] - self.observed[0]).hypot(p[1] - self.observed[1]))
    }
}
pub struct Residual {
    pub landmark: usize,
    pub observed: [f32; 2],
    pub prediction: [f32; 2],
    pub row_delta_us: f64,
}
impl Residual {
    pub fn error(&self) -> f32 {
        (self.observed[0] - self.prediction[0]).hypot(self.observed[1] - self.prediction[1])
    }
}
pub struct Pose {
    pub ns: i64,
    pub position: [f64; 3],
    pub xyzw: [f64; 4],
}
pub struct Frame {
    pub index: i64,
    pub timing: Option<[i64; 5]>,
    pub pair: Option<[i64; 2]>,
    pub views: Vec<(i64, u8, f64)>,
    pub metrics: Vec<(String, f64)>,
}

pub fn sample_times(base: i64, offsets: &[i64], count: usize) -> Option<Vec<i64>> {
    if offsets.len() != count {
        return None;
    }
    offsets
        .iter()
        .map(|offset| base.checked_add(*offset))
        .collect()
}

#[test]
fn time_mapping_preserves_irregularity() {
    assert_eq!(
        sample_times(5, &[0, 995, 1991], 3),
        Some(vec![5, 1000, 1996])
    );
    assert_eq!(sample_times(0, &[0], 2), None);
    assert_eq!(sample_times(i64::MAX, &[1], 1), None);
}
pub mod signals;
