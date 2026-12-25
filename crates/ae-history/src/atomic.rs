//! Escrever um arquivo por inteiro ou não escrever nada — ADR 0006,
//! revisão da etapa 3c: "toda gravação de objeto, manifesto e
//! originais por arquivo temporário + rename atômico". Sem isto, um
//! leitor (o outro processo, ou o mesmo depois de um pane) poderia
//! ver um arquivo pela metade se o processo escritor morresse no
//! meio de um `fs::write` — `rename` dentro do mesmo sistema de
//! arquivos é atômico no POSIX: o leitor vê o conteúdo antigo
//! completo, ou o novo completo, nunca uma mistura.

use std::fs;
use std::io::{self, Write as _};
use std::path::Path;

use crate::lock::HistoryLock;

/// Escreve `content` em `path` via um arquivo temporário (no mesmo
/// diretório, pra `rename` continuar no mesmo sistema de arquivos) +
/// `rename` por cima do destino final. O nome do temporário inclui o
/// PID — já é chamado com `HistoryLock` adquirida (um escritor por
/// vez, por projeto), então o PID já basta pra nunca colidir com
/// outra chamada concorrente de verdade.
pub fn write_atomic(path: &Path, content: &[u8]) -> io::Result<()> {
    let file_name = path
        .file_name()
        .ok_or_else(|| crate::HistoryError::NoFileNameToWrite.into_io())?;
    let tmp_name = format!(
        ".{}.tmp-{}",
        file_name.to_string_lossy(),
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);

    fs::write(&tmp_path, content)?;
    fs::rename(&tmp_path, path)?;
    Ok(())
}

/// Rewrites a log of the history (one JSON object per line) with only
/// the lines `kept` picks, and returns how many bytes went.
///
/// A crash leaves the old file or the new one, never half of one: the
/// new one is written beside it and synced, renamed over it, and the
/// directory synced. [`write_atomic`] doesn't sync; this does, because
/// what it replaces is the only copy.
///
/// Whoever appends to the log waits only for the last step: the lines
/// are picked and written without the history lock, and what was
/// appended meanwhile is added to the new file with it. One at a time
/// per log, or the two would write the same new file.
pub(crate) fn rewrite_log(
    history_dir: &Path,
    path: &Path,
    kept: impl FnOnce(&str) -> io::Result<String>,
) -> io::Result<u64> {
    let before = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(err),
    };
    // A last line without its end may still be being written.
    let whole_lines = &before[..before.rfind('\n').map_or(0, |end| end + 1)];
    let kept = kept(whole_lines)?;
    if kept.len() == whole_lines.len() {
        return Ok(0);
    }

    // Always the same name: one a crash left behind is written over.
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".new");
    let new_path = path.with_file_name(name);
    let mut new = fs::File::create(&new_path)?;
    // Whoever couldn't read the log can't read the new one either.
    new.set_permissions(fs::metadata(path)?.permissions())?;
    new.write_all(kept.as_bytes())?;
    new.sync_all()?;

    {
        let _lock = HistoryLock::acquire(history_dir)?;
        let now = fs::read(path)?;
        let Some(appended) = now.strip_prefix(whole_lines.as_bytes()) else {
            // Not the log that was read: the history was deleted and
            // started again.
            fs::remove_file(&new_path)?;
            return Ok(0);
        };
        if !appended.is_empty() {
            new.write_all(appended)?;
            new.sync_all()?;
        }
        fs::rename(&new_path, path)?;
    }
    // Only for the rename to survive a power cut; the log is whole
    // either way.
    if let Ok(dir) = fs::File::open(history_dir) {
        let _ = dir.sync_all();
    }
    Ok((whole_lines.len() - kept.len()) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Keeps the lines that don't start with "old".
    fn without_old(text: &str) -> io::Result<String> {
        let lines = text.split_inclusive('\n');
        Ok(lines.filter(|line| !line.starts_with("old")).collect())
    }

    #[test]
    fn a_log_rewritten_keeps_what_is_appended_meanwhile() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("log");
        fs::write(&path, "old 1\nnew 1\n").unwrap();
        let freed = rewrite_log(dir.path(), &path, |text| {
            let _lock = HistoryLock::acquire(dir.path())?; // nobody waits for this part
            fs::write(&path, format!("{text}old 2\nnew 2\n"))?;
            without_old(text)
        });
        assert_eq!(freed.unwrap(), 6);
        assert_eq!(fs::read_to_string(&path).unwrap(), "new 1\nold 2\nnew 2\n");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2, "and the lock");
    }

    /// Up to the rename the log is untouched, and what a crash leaves
    /// behind doesn't get into the next rewrite.
    #[test]
    fn a_rewrite_that_stops_halfway_leaves_the_log_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("log");
        let text = "old\nnew\n";
        fs::write(&path, text).unwrap();
        fs::write(dir.path().join("log.new"), "half of a longer li").unwrap();
        let failed = rewrite_log(dir.path(), &path, |_| Err(io::Error::other("stopped")));
        assert!(failed.is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), text);

        #[cfg(unix)]
        let inode = |path| std::os::unix::fs::MetadataExt::ino(&fs::metadata(path).unwrap());
        #[cfg(unix)]
        let before = inode(&path);
        assert_eq!(rewrite_log(dir.path(), &path, without_old).unwrap(), 4);
        assert_eq!(fs::read_to_string(&path).unwrap(), "new\n");
        #[cfg(unix)]
        assert_ne!(inode(&path), before, "another file, never this one cut");
    }

    #[test]
    fn a_log_deleted_and_started_again_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("log");
        fs::write(&path, "old\nnew\n").unwrap();
        let freed = rewrite_log(dir.path(), &path, |text| {
            fs::write(&path, "another\n")?;
            without_old(text)
        });
        assert_eq!(freed.unwrap(), 0);
        assert_eq!(fs::read_to_string(&path).unwrap(), "another\n");
    }

    #[test]
    fn escreve_e_substitui_por_inteiro() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("arquivo.txt");

        write_atomic(&path, b"primeiro").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"primeiro");

        write_atomic(&path, b"segundo, mais longo que o primeiro").unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            b"segundo, mais longo que o primeiro"
        );

        // nenhum temporário sobra no diretório.
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }
}
