//! Keep the original mapping in memory. A program can change the on-disk manifest.
mod tree;
use crate::actions::Actions;
use rustix::fs::{Mode, OFlags, open, openat};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};

/// The knowledge of a working folder as a run found it.
pub(super) struct Found {
    /// What the manifest lists: written back when it changes.
    pub(super) tracked: Vec<Tracked>,
    /// What an earlier run left and the manifest does not list: new only once it changes.
    standing: HashMap<PathBuf, [u8; 32]>,
}

pub(super) struct Tracked {
    id: String,
    version: i64,
    path: PathBuf,
    digest: [u8; 32],
}

fn read(root: &Path, path: &Path) -> io::Result<String> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let mut fd = open(root, flags | OFlags::DIRECTORY, Mode::empty())?;
    for part in path.components() {
        let Component::Normal(name) = part else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        fd = openat(&fd, name, flags, Mode::empty())?;
    }
    let mut file = File::from(fd);
    let meta = file.metadata()?;
    if !meta.is_file() || std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut body = String::new();
    file.read_to_string(&mut body)?;
    Ok(body)
}

pub(super) fn capture(root: &Path) -> io::Result<Found> {
    let manifest: Value = serde_json::from_str(&read(root, Path::new(".fabric/manifest.json"))?)?;
    let mut files = vec![];
    for (id, item) in manifest["items"]
        .as_object()
        .ok_or(io::ErrorKind::InvalidData)?
    {
        let Some(version) = item["version"].as_i64().filter(|&v| v > 0) else {
            continue;
        };
        let mut path = PathBuf::from(
            item["source_path"]
                .as_str()
                .ok_or(io::ErrorKind::InvalidData)?,
        );
        if !path.starts_with("knowledge") {
            continue;
        }
        if path
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if fs::symlink_metadata(root.join(&path)).is_ok_and(|m| m.is_dir()) {
            path.push("index.md")
        }
        let digest = Sha256::digest(read(root, &path)?).into();
        files.push(Tracked {
            id: id.clone(),
            version,
            path,
            digest,
        });
    }
    let standing = tree::entries(root)
        .into_iter()
        .filter_map(|(path, folder)| {
            let digest = tree::digest(root, &path, folder)?;
            Some((path, digest))
        })
        .collect();
    Ok(Found {
        tracked: files,
        standing,
    })
}

fn preserve(root: &Path, edit: &Value) -> io::Result<()> {
    let dir = root.join(".unsaved");
    fs::create_dir_all(&dir)?;
    let base = open(
        &dir,
        OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDONLY,
        Mode::empty(),
    )?;
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    let name = format!("{:032x}.json", u128::from_ne_bytes(bytes));
    let mut file = File::from(openat(
        base,
        &name,
        OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?);
    file.write_all(&serde_json::to_vec_pretty(edit)?)?;
    file.sync_all()?;
    eprintln!(
        "Document could not be saved. Draft at {}",
        dir.join(name).display()
    );
    Ok(())
}

async fn call(
    actions: &Actions,
    cancel: &tokio_util::sync::CancellationToken,
    name: &str,
    input: Value,
) -> Option<Value> {
    tokio::select! {
        biased;
        _=cancel.cancelled()=>None,
        result=actions.call(name,input)=>result.ok(),
    }
}

pub(super) async fn save(
    found: Found,
    space: &Path,
    root: &Path,
    actions: &Actions,
    cancel: &tokio_util::sync::CancellationToken,
) -> io::Result<()> {
    let mut first_err = tree::additions(&found, space, root, actions, cancel, &actions.context)
        .await
        .err();
    for f in found.tracked {
        let Ok(body) = read(space, &f.path) else {
            continue;
        };
        if <[u8; 32]>::from(Sha256::digest(&body)) == f.digest {
            continue;
        }
        let edit = json!({"id":f.id,"version":f.version,"body":body});
        let saved = call(actions, cancel, "edit_document", edit.clone())
            .await
            .is_some();
        if !saved && let Err(err) = preserve(root, &edit) {
            first_err.get_or_insert(err);
        }
    }
    match first_err {
        Some(err) => Err(err),
        None => Ok(()),
    }
}
