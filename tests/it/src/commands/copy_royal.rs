pub(super) mod function {
    use std::path::{Path, PathBuf};

    use gix::{
        Result,
        error::{OptionExt, ResultExt, message},
        fs::Stack,
        pathspec::Pattern,
    };

    pub fn copy_royal(
        dry_run: bool,
        worktree_dir: &Path,
        destination_dir: PathBuf,
        patterns: Vec<Pattern>,
    ) -> Result<()> {
        let prefix = if dry_run { "WOULD" } else { "Will" };
        let repo = gix::open(worktree_dir)?;
        let index = repo.index()?;
        let mut specs = repo.pathspec(
            // TODO: ideally this could accept patterns already.
            patterns.into_iter().map(|p| p.to_bstring()),
            &index,
            gix::worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
            gix::pathspec::Options {
                empty_patterns_match_prefix: true,
                inherit_ignore_case: true,
            },
        )?;
        let mut create_dir = CreateDir { dry_run };
        let mut stack = gix::fs::Stack::new(destination_dir);
        for item in specs
            .index_entries_with_paths(&index)
            .ok_or_raise(|| message("Didn't find a single entry to copy"))?
        {
            let (rela_path, entry) = item?;
            if entry.mode.is_submodule() {
                continue;
            }
            let rela_path = gix::path::from_bstr(rela_path)?;
            let src = worktree_dir.join(&rela_path);
            stack
                .make_relative_path_current(&*rela_path, &mut create_dir)
                .or_error()?;
            let dst = stack.current();

            eprintln!("{prefix} copy \"{}\" to \"{}\"", src.display(), dst.display());
            if !dry_run {
                let content = std::fs::read_to_string(&src)
                    .or_raise(|| message!("Need UTF-8 decodable content in {src:?} - skip binaries with pathspec"))?;
                std::fs::write(dst, remapped(&content)).or_error()?;
            }
        }
        Ok(())
    }

    pub fn remapped(i: &str) -> String {
        i.chars()
            .filter_map(|c| {
                Some(if c.is_alphabetic() {
                    if c.is_uppercase() {
                        match (c as u32) % 10 {
                            0 => 'A',
                            1 => 'E',
                            2 => 'I',
                            3 => 'O',
                            4 => 'U',
                            5 => 'X',
                            6 => 'R',
                            7 => 'S',
                            8 => 'T',
                            9 => 'Y',
                            _ => unreachable!(),
                        }
                    } else {
                        match (c as u32) % 10 {
                            0 => 'a',
                            1 => 'e',
                            2 => 'i',
                            3 => 'o',
                            4 => 'u',
                            5 => 'x',
                            6 => 'r',
                            7 => 's',
                            8 => 't',
                            9 => 'y',
                            _ => unreachable!(),
                        }
                    }
                } else if c.is_whitespace() || c.is_ascii_punctuation() || c.is_ascii_digit() {
                    c
                } else {
                    return None;
                })
            })
            .collect()
    }

    struct CreateDir {
        dry_run: bool,
    }

    impl gix::fs::stack::Delegate for CreateDir {
        fn push_directory(&mut self, stack: &Stack) -> std::io::Result<()> {
            if !self.dry_run && !stack.current().is_dir() {
                std::fs::create_dir(stack.current())?;
            }
            Ok(())
        }

        fn push(&mut self, _is_last_component: bool, _stack: &Stack) -> std::io::Result<()> {
            Ok(())
        }

        fn pop_directory(&mut self) {}
    }
}
pub use function::remapped;
