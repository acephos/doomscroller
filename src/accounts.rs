//! The signed-in accounts. Each sign-in has a browser folder of its own, and each site uses one
//! account at a time. `accounts.json` lists them; passwords never come near it.

use crate::feed::Source;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
pub struct Account {
    pub source: Source,
    /// The browser folder, inside the app's own.
    pub dir: String,
    /// Empty until the site has been open once.
    #[serde(default)]
    pub handle: String,
    #[serde(default)]
    pub on: bool,
}

impl Account {
    /// Where this account's own picture is kept.
    pub fn face(&self) -> PathBuf {
        face(self.source, &self.handle)
    }

    /// Its name or its picture is still to be read from the site.
    pub fn unknown(&self) -> bool {
        self.handle.is_empty() || !self.face().exists()
    }

    pub fn name(&self) -> String {
        match self.handle.as_str() {
            "" => "Name not read yet".to_owned(),
            handle => format!("@{handle}"),
        }
    }
}

fn face(source: Source, handle: &str) -> PathBuf {
    crate::data_dir().join("faces").join(format!("{}-{handle}", source.slug()))
}

/// Takes what [`Source::whoami`] found, a name and the address of a picture, keeps the picture and
/// returns the name.
pub fn meet(source: Source, found: &str) -> String {
    let (handle, picture) = found.split_once(' ').unwrap_or((found, ""));
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '.';
    if handle.is_empty() || !handle.chars().all(plain) {
        return String::new();
    }
    let file = face(source, handle);
    if picture.starts_with("https://")
        && let Ok(bytes) = crate::app::download(picture, 2 << 20)
    {
        let _ = file.parent().map(std::fs::create_dir_all);
        let _ = std::fs::write(file, bytes);
    }
    handle.to_owned()
}

fn file() -> PathBuf {
    crate::data_dir().join("accounts.json")
}

pub fn load() -> Vec<Account> {
    let saved = std::fs::read(file()).ok();
    if let Some(list) = saved.and_then(|b| serde_json::from_slice(&b).ok()) {
        return list;
    }
    // From before there was a list.
    let mut list = Vec::new();
    for dir in ["browser", "browser-spare"] {
        if crate::data_dir().join(dir).exists() {
            list.extend(Source::ALL.map(|source| Account {
                source,
                dir: dir.to_owned(),
                handle: String::new(),
                on: dir == "browser",
            }));
        }
    }
    list
}

/// Changes the list on disk. Both the app and the remote do, so each reads it afresh.
pub fn change(f: impl FnOnce(&mut Vec<Account>)) {
    let mut list = load();
    let before = list.clone();
    f(&mut list);
    if list == before && file().exists() {
        return;
    }
    let partial = file().with_extension("part");
    if let Ok(bytes) = serde_json::to_vec_pretty(&list)
        && std::fs::write(&partial, bytes).is_ok()
    {
        let _ = std::fs::rename(partial, file());
    }
}

/// The folder of the account in use.
pub fn current(source: Source) -> Option<String> {
    let mut list = load().into_iter();
    list.find(|a| a.source == source && a.on).map(|a| a.dir)
}

pub fn choose(list: &mut [Account], source: Source, dir: &str) {
    for account in list.iter_mut().filter(|a| a.source == source) {
        account.on = account.dir == dir;
    }
}

pub fn remove(list: &mut Vec<Account>, source: Source, dir: &str) {
    list.retain(|a| a.source != source || a.dir != dir);
    let next = list.iter().find(|a| a.source == source).map(|a| a.dir.clone());
    if !list.iter().any(|a| a.source == source && a.on)
        && let Some(next) = next
    {
        choose(list, source, &next);
    }
}

pub fn add(source: Source, dir: &str, handle: &str) {
    change(|list| {
        // Signing in again to an account replaces the old sign-in.
        list.retain(|a| a.source != source || (a.dir != dir && (handle.is_empty() || a.handle != handle)));
        list.push(Account {
            source,
            dir: dir.to_owned(),
            handle: handle.to_owned(),
            on: true,
        });
        choose(list, source, dir);
    });
}

/// Deletes the browser folders no account uses. Only where no sign-in can be going on, which has
/// a folder before it has an account.
pub fn sweep() {
    let list = load();
    let Ok(dir) = std::fs::read_dir(crate::data_dir()) else { return };
    for entry in dir.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let ours = name.strip_prefix("browser-").is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()));
        if ours && !list.iter().any(|a| a.dir == name) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// A folder name nothing uses yet.
pub fn new_dir() -> String {
    let at = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs());
    format!("browser-{at}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signing_out_moves_on_to_another_account_of_the_same_site() {
        let account = |source, dir: &str, on| Account {
            source,
            dir: dir.into(),
            handle: String::new(),
            on,
        };
        let mut list = vec![
            account(Source::X, "a", true),
            account(Source::X, "b", false),
            account(Source::Instagram, "a", true),
        ];
        remove(&mut list, Source::X, "a");
        assert_eq!(
            list,
            [account(Source::X, "b", true), account(Source::Instagram, "a", true)]
        );
        remove(&mut list, Source::Instagram, "a");
        assert_eq!(list.len(), 1);
    }
}
