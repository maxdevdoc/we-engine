//! `we budget --profile <id|file.ron> --report <run.json|run.jsonl|run-id|last> [--dist <dir>]`:
//! run report + dist sizes vs a device profile, pass/fail per budget with WE-05xx codes (logic in `we-quality`).

use crate::errors::{WeError, WeResult};
use crate::util::state_dir;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use we_quality::budget;
use we_quality::profile::DeviceProfile;

/// Resolves `--report`: a file, a run id (`.we/runs/<id>.jsonl`) or `last` (newest run log).
pub fn report_path(root: &Path, r: &str) -> WeResult<PathBuf> {
    let p = PathBuf::from(r);
    if p.is_file() {
        return Ok(p);
    }
    let runs = state_dir(root).join("runs");
    if r == "last" {
        // newest run log that has a final report (snapshot runs have none)
        let mut logs: Vec<PathBuf> = std::fs::read_dir(&runs)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
            .collect();
        logs.sort_by_key(|p| std::cmp::Reverse(std::fs::metadata(p).and_then(|m| m.modified()).ok()));
        let newest = logs
            .iter()
            .find(|p| std::fs::read_to_string(p).is_ok_and(|t| t.contains("\"frame_ms_p50\"")))
            .or(logs.first())
            .cloned();
        return newest.ok_or_else(|| WeError::new("WE-0513", format!("no run logs in {}", runs.display())));
    }
    let j = runs.join(format!("{r}.jsonl"));
    if j.is_file() {
        return Ok(j);
    }
    Err(WeError::new("WE-0513", format!("report '{r}' is not a file nor a run id in {}", runs.display())))
}

pub fn budget(root: &Path, profile: &str, report: &str, dist: Option<&Path>) -> WeResult<Value> {
    let prof = DeviceProfile::load(profile).map_err(|e| WeError::new("WE-0512", e))?;
    let rp = report_path(root, report)?;
    let text = std::fs::read_to_string(&rp).map_err(|e| WeError::new("WE-0513", format!("{}: {e}", rp.display())))?;
    let fin = budget::extract_final(&text).map_err(|e| WeError::new("WE-0513", format!("{}: {e}", rp.display())))?;
    let sizes = dist
        .map(|d| budget::dist_sizes(d).map_err(|e| WeError::new("WE-0202", e)))
        .transpose()?;
    let rep = budget::check(&prof, &fin, sizes.as_ref());
    let mut v = rep.to_json();
    v["report"] = json!(rp);
    v["run"] = fin["run"].clone();
    v["dist"] = json!(dist);
    v["table"] = json!(rep.table());
    if rep.ok {
        Ok(v)
    } else {
        Err(WeError::new(
            "WE-0500",
            format!("{} budget(s) over on profile {}:\n{}", rep.failed, prof.id, rep.table().trim_end()),
        )
        .detail(v))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn quality_codes_are_in_the_registry() {
        for (c, t, h) in we_quality::codes::CODES {
            let (_, rt, rh) = crate::errors::lookup(c).unwrap_or_else(|| panic!("{c} not in REGISTRY"));
            assert_eq!((rt, rh), (*t, *h), "{c} differs between we-quality and we-cli");
        }
    }
}
