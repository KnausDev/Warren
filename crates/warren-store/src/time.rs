//! Where time tracking keeps its segments: one JSON line per segment in
//! `time/YYYY-MM.jsonl`, a file per month of the day the segment started.

use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use warren_core::time::Segment;

/// The folder with the month files.
pub fn time_dir() -> PathBuf {
    crate::data_dir().join("time")
}

/// Appends segments to their month files, creating the folder if needed.
pub fn append_segments(dir: &Path, segments: &[Segment]) -> io::Result<()> {
    if segments.is_empty() {
        return Ok(());
    }
    fs::create_dir_all(dir)?;
    for segment in segments {
        let mut line = serde_json::to_string(segment).map_err(io::Error::other)?;
        line.push('\n');
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(month_file(dir, &segment.day))?;
        file.write_all(line.as_bytes())?;
    }
    Ok(())
}

/// Segments from day `from` to day `to` (`YYYY-MM-DD`, both included).
/// Missing files mean no time; a damaged line (say, from a power cut in the
/// middle of a write) is skipped.
pub fn read_segments(dir: &Path, from: &str, to: &str) -> io::Result<Vec<Segment>> {
    let (first, last) = (month(from), month(to));
    let mut names: Vec<PathBuf> = match fs::read_dir(dir) {
        Ok(entries) => entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|path| {
                path.extension().is_some_and(|e| e == "jsonl")
                    && path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .is_some_and(|m| m >= first && m <= last)
            })
            .collect(),
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    names.sort();
    let mut segments = Vec::new();
    for path in names {
        for line in BufReader::new(fs::File::open(&path)?).lines() {
            if let Ok(segment) = serde_json::from_str::<Segment>(&line?)
                && segment.day.as_str() >= from
                && segment.day.as_str() <= to
            {
                segments.push(segment);
            }
        }
    }
    Ok(segments)
}

fn month(day: &str) -> &str {
    day.get(..7).unwrap_or(day)
}

fn month_file(dir: &Path, day: &str) -> PathBuf {
    dir.join(format!("{}.jsonl", month(day)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(day: &str, app: &str) -> Segment {
        Segment {
            day: day.to_owned(),
            project: "my-app".to_owned(),
            app: app.to_owned(),
            start: 100,
            end: 160,
        }
    }

    #[test]
    fn segments_are_read_back_by_day() {
        let dir = tempfile::tempdir().expect("temp dir");
        let written = [
            segment("2026-11-30", "Zed"),
            segment("2026-12-01", "Zed"),
            segment("2026-12-18", "Windows Terminal"),
            segment("2027-01-01", "Zed"),
        ];
        append_segments(dir.path(), &written[..2]).expect("append");
        append_segments(dir.path(), &written[2..]).expect("append");
        fs::write(dir.path().join("notes.txt"), "not time").expect("write");
        let mut file = OpenOptions::new()
            .append(true)
            .open(dir.path().join("2026-12.jsonl"))
            .expect("open");
        file.write_all(b"{\"day\":\"2026-12-1")
            .expect("write half a line");

        let read = read_segments(dir.path(), "2026-12-01", "2026-12-31").expect("read");
        assert_eq!(read, written[1..3]);
    }

    #[test]
    fn no_folder_means_no_time() {
        let dir = tempfile::tempdir().expect("temp dir");
        let read =
            read_segments(&dir.path().join("time"), "2026-12-01", "2026-12-07").expect("read");
        assert!(read.is_empty());
    }
}
