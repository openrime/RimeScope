use anyhow::Result;
use std::fs;
#[test]
fn independent_slam_validates_eye_pts_and_residuals() -> Result<()> {
    let root = std::env::temp_dir().join(format!("independent-slam-{}", std::process::id()));
    fs::create_dir(&root)?;
    fs::create_dir(root.join("geometry"))?;
    fs::create_dir(root.join("trajectories"))?;
    let files = [
        (
            "manifest.json",
            r#"{"kind":"slam","version":1,"clock":"panorama-pts-end-v1","frames":1,"observations":1}"#,
        ),
        (
            "timestamps.csv",
            "frame,eye0_pts_us,eye1_pts_us,imu_center_us,curq_center_us,tarq_key_us\n4,50000,50001,1,2,3\n",
        ),
        ("trajectories/optimized.tum", "0.050000000 0 0 0 0 0 0 1\n"),
        (
            "geometry/landmarks.ply",
            "ply\nformat ascii 1.0\nelement vertex 1\nproperty double x\nproperty double y\nproperty double z\nend_header\n1 2 3\n",
        ),
        (
            "geometry/observations.csv",
            "frame,eye,landmark_id,observation_index,u_px,v_px,source_pts_us\n4,1,0,0,7,9,50001\n",
        ),
        (
            "geometry/predictions.csv",
            "frame,eye,landmark_id,observation_index,u_px,v_px,row_delta_us\n4,1,0,0,10,13,-150\n",
        ),
    ];
    for (p, v) in files {
        fs::write(root.join(p), v)?;
    }
    let s = rimescope_io::load(&root)?;
    assert_eq!(s.observations[&(4, 1)][0].error(), 5.);
    assert!(s.gaussians.is_none());
    fs::write(root.join(files[4].0), files[4].1.replace("50001", "50000"))?;
    assert!(rimescope_io::load(&root).is_err());
    for (p, _) in files {
        fs::remove_file(root.join(p))?;
    }
    for d in ["geometry", "trajectories"] {
        fs::remove_dir(root.join(d))?;
    }
    fs::remove_dir(root)?;
    Ok(())
}
