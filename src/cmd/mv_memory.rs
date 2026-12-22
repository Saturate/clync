use anyhow::Result;
use std::path::{Path, PathBuf};

use crate::memories::{extract_link_target, merge_memory_md};

const INDEX: &str = "MEMORY.md";

pub(super) fn session_memories(session_jsonl: &Path, memory_dir: &Path) -> Vec<PathBuf> {
    let Ok(content) = std::fs::read_to_string(session_jsonl) else {
        return Vec::new();
    };
    memory_entries(memory_dir)
        .unwrap_or_default()
        .into_iter()
        .filter(|path| {
            path.file_name().is_some_and(|name| {
                content.contains(&format!("/memory/{}", name.to_string_lossy()))
            })
        })
        .collect()
}

pub(super) fn move_all_memories(src_dir: &Path, dst_dir: &Path) -> Result<()> {
    if !src_dir.exists() {
        return Ok(());
    }
    let src_index = src_dir.join(INDEX);
    let dst_index = dst_dir.join(INDEX);
    let target_had_index = dst_index.exists();
    move_memories(src_dir, dst_dir, &memory_entries(src_dir)?)?;
    if src_index.exists() && !target_had_index && memory_entries(src_dir)?.is_empty() {
        if dst_index.exists() {
            let src_text = std::fs::read_to_string(&src_index)?;
            let dst_text = std::fs::read_to_string(&dst_index)?;
            let leftover: Vec<&str> = src_text
                .lines()
                .filter(|line| !dst_text.lines().any(|existing| existing == *line))
                .collect();
            write_atomic(&dst_index, &format!("{dst_text}{}", join_lines(&leftover)))?;
            std::fs::remove_file(&src_index)?;
        } else {
            std::fs::create_dir_all(dst_dir)?;
            std::fs::rename(&src_index, &dst_index)?;
        }
    }
    remove_if_drained(src_dir)?;
    if src_index.exists() {
        eprintln!(
            "warning: {} keeps text the target index lacks, left in source",
            src_index.display()
        );
    }
    Ok(())
}

pub(super) fn move_memories(src_dir: &Path, dst_dir: &Path, files: &[PathBuf]) -> Result<()> {
    if files.is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(dst_dir)?;

    let mut moved = Vec::new();
    let mut first_error = None;
    for file in files {
        let Some(os_name) = file.file_name() else {
            continue;
        };
        let name = os_name.to_string_lossy().to_string();
        let dst = dst_dir.join(os_name);
        if std::fs::symlink_metadata(&dst).is_ok() {
            eprintln!("warning: memory {name} already exists in target, left in source");
            continue;
        }
        match std::fs::rename(file, &dst) {
            Ok(()) => {
                println!("  moved memory: {name}");
                moved.push(name);
            }
            Err(e) => {
                eprintln!("warning: memory {name} not moved: {e}");
                first_error.get_or_insert(e);
            }
        }
    }

    if !moved.is_empty() {
        move_index_entries(src_dir, dst_dir, &moved)?;
    }
    match first_error {
        Some(e) => Err(e.into()),
        None => Ok(()),
    }
}

fn memory_entries(memory_dir: &Path) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for entry in std::fs::read_dir(memory_dir)? {
        let entry = entry?;
        if entry.file_name() != INDEX {
            paths.push(entry.path());
        }
    }
    paths.sort();
    Ok(paths)
}

fn links_to_any(line: &str, names: &[String]) -> bool {
    let Some(target) = extract_link_target(line) else {
        return false;
    };
    let target = target.split('#').next().unwrap_or_default();
    let target = target.trim_start_matches("./");
    names
        .iter()
        .any(|name| target == name || target.starts_with(&format!("{name}/")))
}

fn move_index_entries(src_dir: &Path, dst_dir: &Path, moved: &[String]) -> Result<()> {
    let src_index = src_dir.join(INDEX);
    if !src_index.exists() {
        return Ok(());
    }
    let src_text = std::fs::read_to_string(&src_index)?;
    let (moved_lines, kept_lines): (Vec<&str>, Vec<&str>) =
        src_text.lines().partition(|line| links_to_any(line, moved));
    if moved_lines.is_empty() {
        return Ok(());
    }

    let dst_index = dst_dir.join(INDEX);
    let dst_text = if dst_index.exists() {
        let existing = std::fs::read_to_string(&dst_index)?;
        merge_memory_md(&existing, &join_lines(&moved_lines))
    } else {
        let without_kept_links: Vec<&str> = src_text
            .lines()
            .filter(|line| extract_link_target(line).is_none() || links_to_any(line, moved))
            .collect();
        join_lines(&without_kept_links)
    };
    write_atomic(&dst_index, &dst_text)?;
    write_atomic(&src_index, &join_lines(&kept_lines))
}

fn write_atomic(path: &Path, text: &str) -> Result<()> {
    let tmp = path.with_extension("md.clync-tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn join_lines(lines: &[&str]) -> String {
    lines.iter().map(|line| format!("{line}\n")).collect()
}

fn remove_if_drained(src_dir: &Path) -> Result<()> {
    if !memory_entries(src_dir)?.is_empty() {
        return Ok(());
    }
    let src_index = src_dir.join(INDEX);
    if src_index.exists() {
        let text = std::fs::read_to_string(&src_index)?;
        let only_headings = text
            .lines()
            .all(|line| line.trim().is_empty() || line.trim_start().starts_with('#'));
        if !only_headings {
            return Ok(());
        }
        std::fs::remove_file(&src_index)?;
    }
    std::fs::remove_dir(src_dir)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        root: PathBuf,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let root =
                std::env::temp_dir().join(format!("clync-mv-memory-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("src/memory")).unwrap();
            std::fs::create_dir_all(root.join("dst")).unwrap();
            Self { root }
        }

        fn src(&self) -> PathBuf {
            self.root.join("src/memory")
        }

        fn dst(&self) -> PathBuf {
            self.root.join("dst/memory")
        }

        fn write(&self, path: &Path, text: &str) {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        fn read(&self, path: &Path) -> String {
            std::fs::read_to_string(path).unwrap()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn project_move_takes_memories_no_session_mentions() {
        let fx = Fixture::new("unmentioned");
        fx.write(&fx.src().join("orphan.md"), "written by a deleted session");
        fx.write(&fx.src().join("mentioned.md"), "still referenced");
        fx.write(
            &fx.src().join(INDEX),
            "# Memory\n- [Orphan](orphan.md) - orphan\n- [Mentioned](mentioned.md) - mentioned\n",
        );

        move_all_memories(&fx.src(), &fx.dst()).unwrap();

        assert!(fx.dst().join("orphan.md").exists());
        assert!(fx.dst().join("mentioned.md").exists());
        assert_eq!(
            fx.read(&fx.dst().join(INDEX)),
            "# Memory\n- [Orphan](orphan.md) - orphan\n- [Mentioned](mentioned.md) - mentioned\n"
        );
        assert!(!fx.src().exists());
    }

    #[test]
    fn moved_entries_merge_into_existing_target_index() {
        let fx = Fixture::new("existing-index");
        fx.write(&fx.src().join("a.md"), "a");
        fx.write(&fx.src().join(INDEX), "- [A](a.md) - from source\n");
        fx.write(&fx.dst().join("b.md"), "b");
        fx.write(
            &fx.dst().join(INDEX),
            "# Target\n- [B](b.md) - already here\n",
        );

        move_all_memories(&fx.src(), &fx.dst()).unwrap();

        assert_eq!(
            fx.read(&fx.dst().join(INDEX)),
            "# Target\n- [B](b.md) - already here\n- [A](a.md) - from source\n"
        );
        assert!(!fx.src().exists());
    }

    #[test]
    fn name_collision_keeps_file_and_index_entry_in_source() {
        let fx = Fixture::new("collision");
        fx.write(&fx.src().join("same.md"), "source copy");
        fx.write(&fx.src().join("free.md"), "free");
        fx.write(
            &fx.src().join(INDEX),
            "- [Same](same.md) - source\n- [Free](free.md) - free\n",
        );
        fx.write(&fx.dst().join("same.md"), "target copy");
        fx.write(&fx.dst().join(INDEX), "- [Same](same.md) - target\n");

        move_all_memories(&fx.src(), &fx.dst()).unwrap();

        assert_eq!(fx.read(&fx.src().join("same.md")), "source copy");
        assert_eq!(fx.read(&fx.dst().join("same.md")), "target copy");
        assert_eq!(
            fx.read(&fx.src().join(INDEX)),
            "- [Same](same.md) - source\n"
        );
        assert_eq!(
            fx.read(&fx.dst().join(INDEX)),
            "- [Same](same.md) - target\n- [Free](free.md) - free\n"
        );
    }

    #[test]
    fn drained_source_keeps_index_with_prose() {
        let fx = Fixture::new("prose");
        fx.write(&fx.src().join("a.md"), "a");
        fx.write(
            &fx.src().join(INDEX),
            "# Memory\nAlways use pnpm.\n- [A](a.md) - a\n",
        );
        fx.write(&fx.dst().join(INDEX), "# Target\n");

        move_all_memories(&fx.src(), &fx.dst()).unwrap();

        assert_eq!(
            fx.read(&fx.src().join(INDEX)),
            "# Memory\nAlways use pnpm.\n"
        );
        assert_eq!(
            fx.read(&fx.dst().join(INDEX)),
            "# Target\n- [A](a.md) - a\n"
        );
    }

    #[test]
    fn prose_only_index_moves_when_target_has_none() {
        let fx = Fixture::new("prose-only");
        fx.write(&fx.src().join(INDEX), "# Memory\nAlways use pnpm.\n");

        move_all_memories(&fx.src(), &fx.dst()).unwrap();

        assert_eq!(
            fx.read(&fx.dst().join(INDEX)),
            "# Memory\nAlways use pnpm.\n"
        );
        assert!(!fx.src().exists());
    }

    #[test]
    fn copied_prose_does_not_keep_source_alive() {
        let fx = Fixture::new("copied-prose");
        fx.write(&fx.src().join("a.md"), "a");
        fx.write(
            &fx.src().join(INDEX),
            "# Memory\nAlways use pnpm.\n- [A](a.md) - a\n",
        );

        move_all_memories(&fx.src(), &fx.dst()).unwrap();

        assert_eq!(
            fx.read(&fx.dst().join(INDEX)),
            "# Memory\nAlways use pnpm.\n- [A](a.md) - a\n"
        );
        assert!(!fx.src().exists());
    }

    #[test]
    fn collision_keeps_source_entry_when_target_has_no_index() {
        let fx = Fixture::new("collision-no-index");
        fx.write(&fx.src().join("same.md"), "source copy");
        fx.write(&fx.src().join("free.md"), "free");
        fx.write(&fx.src().join(INDEX), "# Mem\n- [Same](same.md) - source\n");
        fx.write(&fx.dst().join("same.md"), "target copy");

        move_all_memories(&fx.src(), &fx.dst()).unwrap();

        assert_eq!(
            fx.read(&fx.src().join(INDEX)),
            "# Mem\n- [Same](same.md) - source\n"
        );
        assert!(fx.dst().join("free.md").exists());
        assert!(!fx.dst().join(INDEX).exists());
    }

    #[test]
    fn external_links_follow_a_whole_index_move() {
        let fx = Fixture::new("external-links");
        fx.write(&fx.src().join("a.md"), "a");
        fx.write(
            &fx.src().join(INDEX),
            "# Memory\n- [A](a.md) - a\n- [Docs](https://example.com) - docs\n",
        );

        move_all_memories(&fx.src(), &fx.dst()).unwrap();

        assert_eq!(
            fx.read(&fx.dst().join(INDEX)),
            "# Memory\n- [A](a.md) - a\n- [Docs](https://example.com) - docs\n"
        );
        assert!(!fx.src().exists());
    }

    #[test]
    fn index_entry_with_fragment_moves_with_its_file() {
        let fx = Fixture::new("fragment");
        fx.write(&fx.src().join("a.md"), "a");
        fx.write(&fx.src().join(INDEX), "- [A](a.md#top) - a\n");

        move_all_memories(&fx.src(), &fx.dst()).unwrap();

        assert_eq!(fx.read(&fx.dst().join(INDEX)), "- [A](a.md#top) - a\n");
        assert!(!fx.src().exists());
    }

    #[test]
    fn index_entry_match_is_exact_not_substring() {
        let fx = Fixture::new("substring");
        fx.write(&fx.src().join("a.md"), "a");
        fx.write(&fx.src().join("data.md"), "data");
        fx.write(
            &fx.src().join(INDEX),
            "- [A](a.md) - a\n- [Data](data.md) - data\n",
        );

        move_memories(&fx.src(), &fx.dst(), &[fx.src().join("a.md")]).unwrap();

        assert_eq!(fx.read(&fx.src().join(INDEX)), "- [Data](data.md) - data\n");
        assert_eq!(fx.read(&fx.dst().join(INDEX)), "- [A](a.md) - a\n");
    }

    #[test]
    fn session_memories_selects_only_mentioned_files() {
        let fx = Fixture::new("session");
        fx.write(&fx.src().join("seen.md"), "seen");
        fx.write(&fx.src().join("unseen.md"), "unseen");
        fx.write(&fx.src().join(INDEX), "- [Seen](seen.md)\n");
        let jsonl = fx.root.join("session.jsonl");
        fx.write(
            &jsonl,
            r#"{"path":"/x/memory/seen.md","note":"/memory/MEMORY.md"}"#,
        );

        let found = session_memories(&jsonl, &fx.src());

        assert_eq!(found, vec![fx.src().join("seen.md")]);
    }
}
