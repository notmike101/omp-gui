//! Linux release installation for a registered WSL user's managed engine.

use super::{PINNED_VERSION, ReleaseMetadata, download_release};
use crate::wsl::WslTarget;
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Read},
    process::Stdio,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ManagedLinux {
    pub version: String,
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

const PROBE: Duration = Duration::from_secs(30);
const TRANSFER: Duration = Duration::from_secs(660);

const PLATFORM: &str = r#"
set -eu
arch=$(uname -m)
case "$arch" in
    x86_64) loader=/lib64/ld-linux-x86-64.so.2; musl=/lib/ld-musl-x86_64.so.1 ;;
    aarch64) loader=/lib/ld-linux-aarch64.so.1; musl=/lib/ld-musl-aarch64.so.1 ;;
    *) exit 4 ;;
esac
if [ -e "$musl" ]; then
    libc=musl
elif [ -e "$loader" ] || getconf GNU_LIBC_VERSION >/dev/null 2>&1; then
    libc=glibc
else
    exit 4
fi
printf '%s %s\n' "$arch" "$libc"
"#;

// Both the staging directory and the published directory are on the guest user's filesystem.
const INSTALL: &str = r#"
set -eu
umask 077
mode=$1
version=$2
sha=$3
size=$4
home=$HOME
[ -n "$home" ] && [ -d "$home" ] && [ -O "$home" ] &&
    [ "$(realpath -- "$home")" = "$home" ] || exit 4
root=$home/.local/share/omp-gui/managed-omp
release=$root/v$version-$sha
path=$release/omp

validate_layout() {
    nearest=$root
    while [ ! -e "$nearest" ]; do
        [ ! -L "$nearest" ] || return 1
        nearest=$(dirname -- "$nearest")
    done
    [ -d "$nearest" ] && [ -O "$nearest" ] &&
        [ "$(realpath -- "$nearest")" = "$nearest" ]
}
validate_release() {
    if [ -e "$release" ] || [ -L "$release" ]; then
        [ -d "$release" ] && [ -O "$release" ] &&
            [ "$(realpath -- "$release")" = "$release" ] || return 1
    fi
    if [ -e "$path" ] || [ -L "$path" ]; then
        [ -f "$path" ] && [ -O "$path" ] &&
            [ "$(realpath -- "$path")" = "$path" ] || return 1
    fi
}
verify() {
    binary=$1
    [ -f "$binary" ] && [ -O "$binary" ] && [ -x "$binary" ] &&
        [ "$(realpath -- "$binary")" = "$binary" ] || exit 5
    [ "$(stat -c %s -- "$binary")" = "$size" ] || exit 5
    actual=$(sha256sum < "$binary")
    [ "${actual%% *}" = "$sha" ] || exit 5
    reported=$(timeout 15 "$binary" --version) || exit 6
    [ "${reported#omp/}" = "$version" ] || exit 6
}
validate_layout || exit 4
validate_release || exit 4
if [ "$mode" != install ]; then
    [ -f "$path" ] || exit 3
    verify "$path"
else
    mkdir -p -- "$root"
    validate_layout && validate_release || exit 4
    stage_parent=$root
    if [ -d "$release" ]; then stage_parent=$release; fi
    stage=$(mktemp -d "$stage_parent/.stage-XXXXXXXXXX")
    trap 'rm -f -- "$stage/omp"; rmdir -- "$stage"' EXIT
    cat > "$stage/omp"
    chmod 700 -- "$stage/omp"
    verify "$stage/omp"
    sync -f -- "$stage/omp"
    if [ "$stage_parent" = "$release" ]; then
        validate_layout && validate_release || exit 4
        [ -d "$release" ] || exit 7
        mv -fT -- "$stage/omp" "$path" || exit 7
    else
        mv -nT -- "$stage" "$release" || [ -d "$release" ] || exit 7
        validate_release || exit 4
        if [ ! -d "$stage" ]; then trap - EXIT; fi
    fi
    verify "$path"
fi
printf '%s\n' "$path"
"#;

pub(crate) fn release(target: &WslTarget) -> Result<ReleaseMetadata, String> {
    let platform = invoke(target, PLATFORM, &[], None, PROBE)?
        .ok_or("Could not detect the WSL architecture and libc")?;
    release_for(&platform)
}

fn release_for(platform: &str) -> Result<ReleaseMetadata, String> {
    let (asset, size, sha256) = match platform {
        "x86_64 glibc" => (
            "omp-linux-x64",
            309_758_128,
            "426c08121237d300912ae86359bc3d5c56feb52e0b8b2159d7ec782468faed96",
        ),
        "aarch64 glibc" => (
            "omp-linux-arm64",
            259_771_384,
            "4cd48a025a55673ea93d9d041697eed52d8805822a856b50b8e7d0261ed8a7a5",
        ),
        "x86_64 musl" => (
            "omp-linux-musl-x64",
            256_185_880,
            "878931d964aeb3282750ebb255eb50e0c931ea4711dc9a0d038b24757684c2a8",
        ),
        "aarch64 musl" => (
            "omp-linux-musl-arm64",
            252_124_376,
            "a8e67992b57f91b6fd4fa0ae6d356dc72ff80bbcca3f2637fb3bbed6bb154538",
        ),
        _ => return Err("Managed WSL OMP requires Linux x64 or ARM64 with glibc or musl".into()),
    };
    let url = match asset {
        "omp-linux-x64" => {
            "https://github.com/can1357/oh-my-pi/releases/download/v19.3.0/omp-linux-x64"
        }
        "omp-linux-arm64" => {
            "https://github.com/can1357/oh-my-pi/releases/download/v19.3.0/omp-linux-arm64"
        }
        "omp-linux-musl-x64" => {
            "https://github.com/can1357/oh-my-pi/releases/download/v19.3.0/omp-linux-musl-x64"
        }
        _ => "https://github.com/can1357/oh-my-pi/releases/download/v19.3.0/omp-linux-musl-arm64",
    };
    Ok(ReleaseMetadata {
        version: PINNED_VERSION,
        tag: "v19.3.0",
        asset,
        url,
        size,
        sha256,
    })
}

pub(crate) fn install(target: &WslTarget) -> Result<ManagedLinux, String> {
    let release = release(target)?;
    let size = release.size.to_string();
    let args = ["check", release.version, release.sha256, &size];
    let path = match invoke(target, INSTALL, &args, None, PROBE)? {
        Some(path) => path,
        None => {
            let source = download_release(release)?.take(release.size + 1);
            let args = ["install", release.version, release.sha256, &size];
            invoke(target, INSTALL, &args, Some(Box::new(source)), TRANSFER)?
                .ok_or("WSL did not publish the OMP release")?
        }
    };
    Ok(ManagedLinux {
        version: release.version.into(),
        path,
        size: release.size,
        sha256: release.sha256.into(),
    })
}

pub(crate) fn probe(target: &WslTarget, candidate: &ManagedLinux) -> Result<String, String> {
    if !super::valid_version(&candidate.version)
        || candidate.sha256.len() != 64
        || !candidate
            .sha256
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        || candidate.size == 0
    {
        return Err("Invalid managed WSL release metadata".into());
    }
    let size = candidate.size.to_string();
    let args = ["probe", &candidate.version, &candidate.sha256, &size];
    let path = invoke(target, INSTALL, &args, None, PROBE)?
        .ok_or("The managed WSL copy is missing. Reinstall or roll back in this distro.")?;
    if path != candidate.path {
        return Err(
            "Managed WSL executable does not match the selected distro user's installation".into(),
        );
    }
    Ok(path)
}

type Input = Box<dyn Read + Send + Sync>;

fn invoke(
    target: &WslTarget,
    script: &str,
    args: &[&str],
    input: Option<Input>,
    limit: Duration,
) -> Result<Option<String>, String> {
    let mut child = target
        .command("/bin/sh")
        .map_err(|err| err.to_string())?
        .args(["-c", script, "omp-gui-managed"])
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| format!("Could not start the WSL installer: {err}"))?;
    let reader = child.stdout.take().expect("piped output");
    let (send, stdout) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = reader.take(4097).read_to_end(&mut bytes).map(|_| bytes);
        let _ = send.send(result);
    });
    let writer = input.map(|mut source| {
        let mut file = child.stdin.take().expect("piped input");
        let (send, receive) = mpsc::channel();
        thread::spawn(move || {
            let _ = send.send(io::copy(&mut source, &mut file));
        });
        receive
    });
    let deadline = Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(25)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("WSL installer did not finish in time".into());
            }
        }
    };
    if !status.success() {
        return match status.code() {
            Some(3) if script == INSTALL => Ok(None),
            Some(5) if script == INSTALL && args.first() == Some(&"check") => Ok(None),
            Some(4) if script == PLATFORM => Err("Managed WSL OMP requires Linux x64 or ARM64 with glibc or musl".into()),
            Some(4) => Err("The WSL managed directory or executable is not a regular path owned by the distro user".into()),
            Some(5) => Err("Managed WSL OMP failed its size or SHA-256 integrity check".into()),
            Some(6) => Err("Managed WSL OMP could not report the required version in the distro. Check its runtime dependencies.".into()),
            Some(7) => Err("Could not publish the managed WSL OMP executable. Check permissions and free space in the selected distro.".into()),
            _ => Err(format!("The WSL installer exited with {status}")),
        };
    }
    let remaining = || deadline.saturating_duration_since(Instant::now());
    if let Some(writer) = writer {
        writer
            .recv_timeout(remaining())
            .map_err(|_| "WSL installer input did not close")?
            .map_err(|err| format!("Could not deliver the complete WSL OMP asset: {err}"))?;
    }
    let bytes = stdout
        .recv_timeout(remaining())
        .map_err(|_| "WSL installer output did not close")?
        .map_err(|err| format!("Could not read WSL installer output: {err}"))?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| "Invalid WSL installer output")?
        .trim_end_matches(['\r', '\n']);
    if bytes.len() > 4096 || text.is_empty() || text.chars().any(char::is_control) {
        return Err("Invalid WSL installer output".into());
    }
    Ok(Some(text.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "downloads the official Linux asset into the default user home of a disposable WSL distro"]
    fn official_linux_release_installs_and_reuses() {
        let distro = std::env::var("OMP_GUI_INSTALL_TEST_WSL_DISTRO")
            .expect("Set OMP_GUI_INSTALL_TEST_WSL_DISTRO to a disposable test distro");
        let target = WslTarget::new(&distro, "/", crate::wsl::WslUser::Default).unwrap();
        let candidate = install(&target).unwrap();
        assert_eq!(candidate.version, PINNED_VERSION);
        assert_eq!(probe(&target, &candidate).unwrap(), candidate.path);
        assert_eq!(install(&target).unwrap(), candidate);

        let result = target
            .command("/bin/sh")
            .unwrap()
            .args([
                "-c",
                r#"
set -eu
script=$1
source=$2
shift 2
HOME=$(mktemp -d /tmp/omp-gui-managed-repair-XXXXXXXXXX)
export HOME
trap 'rm -rf -- "$HOME"' EXIT
run() { /bin/sh -c "$script" fixture "$@"; }
path=$(run install "$@" < "$source")
printf 'invalid installed bytes' > "$path"
code=0
run check "$@" || code=$?
[ "$code" -eq 5 ]
code=0
printf 'invalid staged bytes' | run install "$@" || code=$?
[ "$code" -eq 5 ]
[ "$(cat "$path")" = 'invalid installed bytes' ]
[ "$(run install "$@" < "$source")" = "$path" ]
rm -- "$path"
[ "$(run install "$@" < "$source")" = "$path" ]
[ "$(run probe "$@")" = "$path" ]
rm -- "$path"
ln -s -- "$source" "$path"
code=0
run check "$@" || code=$?
[ "$code" -eq 4 ] && [ -L "$path" ]
"#,
                "fixture",
                INSTALL,
                &candidate.path,
                &candidate.version,
                &candidate.sha256,
                &candidate.size.to_string(),
            ])
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
    }

    #[test]
    fn guest_platform_selects_only_exact_glibc_and_musl_assets() {
        let glibc = release_for("x86_64 glibc").unwrap();
        let musl = release_for("x86_64 musl").unwrap();
        assert_eq!(glibc.asset, "omp-linux-x64");
        assert_eq!(glibc.size, 309_758_128);
        assert_eq!(musl.asset, "omp-linux-musl-x64");
        assert_eq!(musl.size, 256_185_880);
        assert_eq!(
            release_for("aarch64 glibc").unwrap().asset,
            "omp-linux-arm64"
        );
        assert_eq!(
            release_for("aarch64 musl").unwrap().asset,
            "omp-linux-musl-arm64"
        );
        assert!(release_for("x86_64 unknown").is_err());
        assert!(release_for("riscv64 musl").is_err());
    }
}
