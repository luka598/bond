use std::{env, fs};

pub fn load_txt(filename: &str) -> Vec<String> {
    let Ok(cwd) = env::current_dir() else {
        return Vec::new();
    };

    let mut dirs: Vec<_> = cwd.ancestors().collect();
    dirs.reverse();

    dirs.into_iter()
        .filter_map(|dir| fs::read_to_string(dir.join(filename)).ok())
        .filter(|s| !s.trim().is_empty())
        .collect()
}
