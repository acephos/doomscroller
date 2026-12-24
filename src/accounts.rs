//! Signed-in accounts (`accounts.json`); each sign-in owns a browser folder and per-account caches.

use crate::feed::Source;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
pub struct Account {
    pub source: Source,
    pub dir: String,
    #[serde(default)]
    pub handle: String,
    #[serde(default)]
    pub on: bool,
}

impl Account {
    pub fn face(&self) -> PathBuf { face(self.source, &self.handle) }
    pub fn unknown(&self) -> bool { self.handle.is_empty() || !self.face().exists() }
    pub fn name(&self) -> String {
        if self.handle.is_empty() { "Name not read yet".into() } else { format!("@{}", self.handle) }
    }
}

fn face(source: Source, handle: &str) -> PathBuf {
    crate::data_dir().join("faces").join(format!("{}-{handle}", source.slug()))
}

pub fn api_path(source: Source, dir: &str) -> PathBuf {
    crate::data_dir().join(format!("api-{}-{dir}.json", source.slug()))
}

pub fn feed_path(source: Source, dir: &str) -> PathBuf {
    crate::data_dir().join(format!("feed-{}-{dir}.json", source.slug()))
}

pub fn meet(source: Source, found: &str) -> String {
    let (handle, picture) = found.split_once(' ').unwrap_or((found, ""));
    if handle.is_empty() || !handle.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.') {
        return String::new();
    }
    let file = face(source, handle);
    if picture.starts_with("https://") && let Ok(bytes) = crate::app::download(picture, 2 << 20) {
        let _ = file.parent().map(std::fs::create_dir_all);
        let _ = std::fs::write(file, bytes);
    }
    handle.to_owned()
}

fn file() -> PathBuf { crate::data_dir().join("accounts.json") }

pub fn load() -> Vec<Account> {
    if let Some(list) = std::fs::read(file()).ok().and_then(|b| serde_json::from_slice(&b).ok()) {
        return list;
    }
    let mut list = Vec::new();
    for dir in ["browser", "browser-spare"] {
        if crate::data_dir().join(dir).exists() {
            list.extend(Source::ALL.map(|source| Account { source, dir: dir.into(), handle: String::new(), on: dir == "browser" }));
        }
    }
    list
}

pub fn change(f: impl FnOnce(&mut Vec<Account>)) {
    let mut list = load();
    let before = list.clone();
    f(&mut list);
    if list == before && file().exists() { return; }
    let partial = file().with_extension("part");
    if let Ok(bytes) = serde_json::to_vec_pretty(&list) && std::fs::write(&partial, bytes).is_ok() {
        let _ = std::fs::rename(partial, file());
    }
}

pub fn current(source: Source) -> Option<String> {
    load().into_iter().find(|a| a.source == source && a.on).map(|a| a.dir)
}

#[derive(PartialEq, Debug)]
pub enum Owned { Dir(String), No, /** Some names here aren't known yet, so it may be one of them. */ Unsure }

/// Whether the account with this name is signed in here.
pub fn owned(list: &[Account], source: Source, name: &str) -> Owned {
    let mut here = list.iter().filter(|a| a.source == source);
    match here.clone().find(|a| a.handle.eq_ignore_ascii_case(name)) {
        Some(a) => Owned::Dir(a.dir.clone()),
        None if here.any(|a| a.handle.is_empty()) => Owned::Unsure,
        None => Owned::No,
    }
}

pub fn choose(list: &mut [Account], source: Source, dir: &str) {
    for a in list.iter_mut().filter(|a| a.source == source) { a.on = a.dir == dir; }
}

pub fn remove(list: &mut Vec<Account>, source: Source, dir: &str) {
    list.retain(|a| a.source != source || a.dir != dir);
    let next = list.iter().find(|a| a.source == source).map(|a| a.dir.clone());
    if !list.iter().any(|a| a.source == source && a.on) && let Some(next) = next {
        choose(list, source, &next);
    }
}

pub fn purge_caches(source: Source, dir: &str) {
    let _ = std::fs::remove_file(api_path(source, dir));
    let _ = std::fs::remove_file(feed_path(source, dir));
}

pub fn add(source: Source, dir: &str, handle: &str) {
    change(|list| {
        list.retain(|a| a.source != source || (a.dir != dir && (handle.is_empty() || a.handle != handle)));
        list.push(Account { source, dir: dir.into(), handle: handle.into(), on: true });
        choose(list, source, dir);
    });
}

pub fn new_dir() -> String {
    format!("browser-{}", std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signing_out_moves_on_to_another_account_of_the_same_site() {
        let a = |source, dir: &str, on| Account { source, dir: dir.into(), handle: String::new(), on };
        let mut list = vec![a(Source::X, "a", true), a(Source::X, "b", false), a(Source::Instagram, "a", true)];
        remove(&mut list, Source::X, "a");
        assert_eq!(list, [a(Source::X, "b", true), a(Source::Instagram, "a", true)]);
        remove(&mut list, Source::Instagram, "a");
        assert_eq!(list.len(), 1);
        assert_eq!(owned(&list, Source::X, "bob"), Owned::Unsure);
        list[0].handle = "Bob".into();
        assert_eq!((owned(&list, Source::X, "bob"), owned(&list, Source::X, "ann"), owned(&list, Source::Instagram, "bob")), (Owned::Dir("b".into()), Owned::No, Owned::No));
    }
}
