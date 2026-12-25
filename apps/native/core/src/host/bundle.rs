//! The server that comes with the app, and the folder it keeps its data in.
use std::{env, io, path::{Path, PathBuf}, time::Duration};

use super::process;

const SERVER_VARIABLE: &str = "RS3_NATIVE_SERVER";
const EXECUTABLE: &str = if cfg!(windows) { "rs3.exe" } else { "rs3" };

#[derive(Clone, Debug)]
pub struct Bundle {
    /// The unpacked CLI archive's executable, unless this build came without one.
    pub server: Option<PathBuf>,
    /// The rs3 home. Never the released apps' while this client keeps settings of its own.
    pub home: PathBuf,
    /// Where the app keeps the server's output and its notes about running servers.
    pub notes: PathBuf,
}

impl Bundle {
    /// `directory` is where the app keeps its own settings.
    pub fn find(directory: &Path) -> Self {
        let beside = env::current_exe().ok().and_then(|program| Some(program.canonicalize().ok()?.parent()?.join("server").join(EXECUTABLE)));
        let chosen = env::var_os(SERVER_VARIABLE).filter(|path| !path.is_empty()).map(PathBuf::from);
        Self { server: chosen.or(beside).filter(|server| server.is_file()), home: directory.join("home"), notes: directory.join("server") }
    }

    /// The version of the bundled server, which servers started elsewhere have to match.
    pub async fn version(&self) -> Result<String, String> {
        let server = self.server.as_ref().ok_or("This build of rs3 comes without a server.")?;
        let mut command = process::command(server);
        command.arg("--version");
        let output = process::run(command, None, Duration::from_secs(20)).await.map_err(|error| format!("The bundled server does not run: {error:?}"))?;
        let text = String::from_utf8_lossy(&output.stdout);
        text.trim().strip_prefix("rs3 v").map(str::to_owned).ok_or_else(|| "The bundled server does not say its version.".into())
    }

    /// Creates the folders, readable to this user only.
    pub(super) fn prepare(&self) -> io::Result<()> {
        for folder in [&self.home, &self.notes] {
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            builder.create(folder)?;
        }
        Ok(())
    }
}
