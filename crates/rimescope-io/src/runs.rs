//! Compare a single scalar metric over a declared, fixed evaluation protocol.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

type Values = BTreeMap<String, Option<f64>>;
enum Trial {
    Failed(String),
    Complete(Values),
}

fn nonempty<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .with_context(|| format!("missing {key}"))
}

fn parse(v: &Value) -> Result<BTreeMap<u64, Trial>> {
    ensure!(v["version"] == 1, "expected run record version 1");
    let p = &v["protocol"];
    for key in [
        "dataset_sha256",
        "calibration_sha256",
        "clock_sha256",
        "split_sha256",
        "mask_sha256",
    ] {
        let digest = nonempty(p, key)?;
        ensure!(
            digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid {key}"
        );
    }
    for key in ["projection", "sampling", "metric", "unit"] {
        nonempty(p, key)?;
    }
    for key in ["model", "revision", "backend"] {
        nonempty(v, key)?;
    }
    ensure!(
        matches!(
            nonempty(p, "mode")?,
            "replay" | "held_prediction" | "geometry"
        ),
        "invalid evaluation mode"
    );
    ensure!(
        p["budget"].as_object().is_some_and(|b| !b.is_empty()),
        "missing budget"
    );
    let mut out = BTreeMap::new();
    for r in v["trials"].as_array().context("expected trials")? {
        let seed = r["seed"].as_u64().context("missing seed")?;
        let trial = if r.get("failure").is_some() {
            ensure!(r.get("samples").is_none(), "ambiguous trial");
            Trial::Failed(nonempty(r, "failure")?.to_owned())
        } else {
            let mut samples = Values::new();
            for s in r["samples"].as_array().context("missing samples")? {
                let id = nonempty(s, "id")?;
                let value = s
                    .get("value")
                    .context("missing value, use null for unavailable")?;
                let x = if value.is_null() {
                    None
                } else {
                    Some(
                        value
                            .as_f64()
                            .filter(|x| x.is_finite())
                            .context("invalid scalar")?,
                    )
                };
                ensure!(
                    samples.insert(id.to_owned(), x).is_none(),
                    "duplicate observation {id}"
                );
            }
            ensure!(!samples.is_empty(), "empty trial, record a failure instead");
            Trial::Complete(samples)
        };
        ensure!(out.insert(seed, trial).is_none(), "duplicate trial seed");
    }
    ensure!(!out.is_empty(), "no trials");
    Ok(out)
}

fn reason(trial: Option<&Trial>) -> Option<&str> {
    match trial {
        None => Some("missing seed"),
        Some(Trial::Failed(s)) => Some(s),
        _ => None,
    }
}

pub fn compare(base: &Value, candidate: &Value) -> Result<Value> {
    let a = parse(base)?;
    let b = parse(candidate)?;
    ensure!(
        base["protocol"] == candidate["protocol"],
        "different measurement protocol or budget"
    );
    let mut rows = vec![];
    let mut diffs = vec![];
    let mut complete = true;
    for seed in a.keys().chain(b.keys()).collect::<BTreeSet<_>>() {
        let (l, r) = (a.get(seed), b.get(seed));
        let (Some(Trial::Complete(x)), Some(Trial::Complete(y))) = (l, r) else {
            complete = false;
            rows.push(json!({"seed":seed,"left_failure":reason(l),"right_failure":reason(r)}));
            continue;
        };
        // Stable observation IDs fix the accumulation order. Samples are unweighted.
        let mut sum = [0.; 2];
        let mut n = 0;
        for (id, v) in x {
            if let (Some(u), Some(Some(w))) = (v, y.get(id)) {
                sum[0] += u;
                sum[1] += w;
                n += 1;
            }
        }
        let means = if n == 0 {
            complete = false;
            None
        } else {
            let m = sum.map(|t| t / n as f64);
            let d = m[1] - m[0];
            ensure!(d.is_finite(), "nonfinite paired mean");
            diffs.push(d);
            Some(json!({"left":m[0],"right":m[1],"delta":d}))
        };
        rows.push(
            json!({"seed":seed,"left_total":x.len(),"right_total":y.len(),
            "left_valid":x.values().flatten().count(),"right_valid":y.values().flatten().count(),
            "common":n,"left_excluded":x.len()-n,"right_excluded":y.len()-n,"means":means}),
        );
    }
    diffs.sort_by(f64::total_cmp);
    let summary = if diffs.is_empty() {
        None
    } else {
        let mid = diffs.len() / 2;
        let median = diffs[mid] * 0.5 + diffs[(diffs.len() - 1) / 2] * 0.5;
        Some(json!({"min":diffs.first(),"median":median,"max":diffs.last()}))
    };
    let info =
        |v: &Value| json!({"model":v["model"],"revision":v["revision"],"backend":v["backend"]});
    Ok(
        json!({"version":1,"protocol":base["protocol"],"left":info(base),"right":info(candidate),
        "paired_seeds":diffs.len(),"exploratory":!complete||diffs.len()<5,
        "delta_right_minus_left":summary,"trials":rows}),
    )
}

pub fn files(left: &Path, right: &Path) -> Result<Value> {
    let read = |p: &Path| -> Result<(Value, String)> {
        ensure!(
            p.metadata()?.len() <= 64 * 1024 * 1024,
            "run record too large"
        );
        let data = std::fs::read(p)?;
        Ok((
            serde_json::from_slice(&data)?,
            format!("{:x}", Sha256::digest(&data)),
        ))
    };
    let (a, x) = read(left)?;
    let (b, y) = read(right)?;
    let mut out = compare(&a, &b)?;
    out["records_sha256"] = json!([x, y]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Value {
        let h = "0".repeat(64);
        json!({"version":1,"model":"candidate","backend":"cpu","revision":"a",
            "protocol":{"dataset_sha256":h,"split_sha256":h,"mask_sha256":h,"calibration_sha256":h,"clock_sha256":h,
                "mode":"geometry","sampling":"paired","projection":"lens","budget":{"steps":1},"metric":"error","unit":"deg"},
            "trials":[{"seed":2,"samples":[{"id":"a","value":0.5},{"id":"b","value":null},{"id":"c","value":1.}]},
                {"seed":1,"failure":"missing frame"}]})
    }
    #[test]
    fn stable_support_and_partial_runs() -> Result<()> {
        let a = fixture();
        let mut b = a.clone();
        b["model"] = json!("other");
        b["trials"][0]["samples"][0]["value"] = json!(1.);
        b["trials"][0]["samples"][1]["value"] = json!(10.);
        let r = compare(&a, &b)?;
        assert_eq!(r["paired_seeds"], 1);
        assert_eq!(r["trials"][0]["right_failure"], "missing frame");
        assert_eq!(r["trials"][1]["common"], 2);
        assert_eq!(r["delta_right_minus_left"]["median"], 0.25);
        b["trials"][0]["samples"].as_array_mut().unwrap().reverse();
        b["trials"].as_array_mut().unwrap().reverse();
        b["elapsed_ms"] = json!(1e6);
        assert_eq!(r, compare(&a, &b)?);
        b["trials"].as_array_mut().unwrap().remove(0);
        assert_eq!(
            compare(&a, &b)?["trials"][0]["right_failure"],
            "missing seed"
        );
        Ok(())
    }

    #[test]
    fn protocol_changes_and_ambiguous_samples_are_rejected() {
        let a = fixture();
        for k in [
            "mode",
            "projection",
            "sampling",
            "clock_sha256",
            "mask_sha256",
            "split_sha256",
            "unit",
        ] {
            let mut b = a.clone();
            b["protocol"][k] = json!("a".repeat(64));
            assert!(compare(&a, &b).is_err());
        }
        let mut b = a.clone();
        b["protocol"]["budget"]["steps"] = json!(2);
        assert!(compare(&a, &b).is_err());
        b = a.clone();
        b["trials"][0]["samples"][1]["id"] = json!("a");
        assert!(compare(&a, &b).is_err());
    }

    #[test]
    fn five_complete_seeds_report_the_distribution() -> Result<()> {
        let mut a = fixture();
        let mut b = a.clone();
        let trials = |offset: f64| {
            (1..=5)
                .map(|seed| json!({"seed":seed,"samples":[{"id":"a","value":offset*seed as f64}]}))
                .collect::<Vec<_>>()
        };
        a["trials"] = json!(trials(0.));
        b["trials"] = json!(trials(1.));
        let r = compare(&a, &b)?;
        assert_eq!(r["exploratory"], false);
        assert_eq!(
            r["delta_right_minus_left"],
            json!({"median":3.,"min":1.,"max":5.})
        );
        b["trials"][4]["samples"][0]["id"] = json!("other");
        let r = compare(&a, &b)?;
        assert_eq!(r["paired_seeds"], 4);
        assert_eq!(r["exploratory"], true);
        Ok(())
    }
}
