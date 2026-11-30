use super::*;
use crate::wsl::{BunOwnership, WslTarget};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(in crate::host::engines) struct Repair {
    launcher: String,
    manager: String,
    modules: String,
    platform: String,
}

pub(super) struct Plan {
    root: Root,
    selected: String,
    entry: String,
    version: String,
    ownership: BunOwnership,
    repair: Repair,
}

impl Plan {
    pub(super) fn matches_root(&self, root: &Root) -> bool {
        self.root.id == root.id
            && self.root.environment == root.environment
            && self.root.path == root.path
    }
}

fn packages(platform: &str) -> [String; 3] {
    [
        PACKAGES[0].into(),
        PACKAGES[1].into(),
        format!("{}-{platform}", PACKAGES[1]),
    ]
}

fn detect(target: &WslTarget, root: &Root, selected: &str, version: &str) -> Option<Plan> {
    if stable_triplet(version)? >= stable_triplet(PINNED_VERSION)? {
        return None;
    }
    let platform = match install::wsl::release(target).ok()?.asset {
        "omp-linux-x64" => "linux-x64",
        "omp-linux-arm64" => "linux-arm64",
        _ => return None,
    };
    let omp = target.external_installation(selected, MANAGER_LIMIT).ok()?;
    if manager_name(&omp.manifest).is_some() || omp.launcher == omp.resolved {
        return None;
    }
    let ownership = target.bun_installation(&omp).ok()?;
    if ownership.version != version || stable_triplet(&ownership.manager_version)? < [1, 4, 4] {
        return None;
    }
    let repair = Repair {
        launcher: omp.launcher,
        manager: ownership.manager.clone(),
        modules: ownership.modules.clone(),
        platform: platform.into(),
    };
    Some(Plan {
        root: root.clone(),
        selected: selected.into(),
        entry: omp.resolved,
        version: version.into(),
        ownership,
        repair,
    })
}

pub(in crate::host::engines) fn preview(
    app: &App,
    root: &Root,
    target: &WslTarget,
    selection: &WslSelection,
    version: Option<&str>,
) -> Result<Option<Value>> {
    let Some(plan) =
        version.and_then(|version| detect(target, root, selection.executable(), version))
    else {
        return Ok(None);
    };
    let mut host = app.lock()?;
    if &wsl_selection(&host.db, root)? != selection {
        return Ok(None);
    }
    let description = json!({"launcher":plan.repair.launcher,"manager":plan.repair.manager,
        "manager_version":plan.ownership.manager_version,"packages_dir":plan.repair.modules,
        "installed":plan.version,"target":PINNED_VERSION,"registry":REGISTRY,
        "environment":root.environment,"packages":packages(&plan.repair.platform).map(|name| format!("{name}@{PINNED_VERSION}"))});
    Ok(save_preview(
        &mut host.bun_update,
        TargetPlan::Wsl(plan),
        description,
    ))
}

pub(in crate::host::engines) fn verified(
    target: &WslTarget,
    selected: &str,
    repair: &Repair,
) -> bool {
    let Ok(omp) = target.external_installation(selected, MANAGER_LIMIT) else {
        return false;
    };
    let Ok(owner) = target.bun_installation(&omp) else {
        return false;
    };
    if omp.launcher != repair.launcher
        || owner.manager != repair.manager
        || owner.modules != repair.modules
        || owner.version != PINNED_VERSION
    {
        return false;
    }
    let names = packages(&repair.platform);
    let script = r#"
        modules=$1
        shift
        exec 9<"$modules/.." || exit 1
        flock -sn 9 || exit 1
        for name do
            head -c 65537 -- "$modules/$name/package.json" || exit 1
            printf '\0'
        done
    "#;
    let Ok(bytes) = target.guest_output(
        "/bin/sh",
        &[
            "-c",
            script,
            "omp-gui",
            &repair.modules,
            &names[0],
            &names[1],
            &names[2],
        ],
        "WSL Bun package verification",
        Duration::from_secs(10),
    ) else {
        return false;
    };
    let Some(bytes) = bytes.strip_suffix(&[0]) else {
        return false;
    };
    let manifests: Vec<_> = bytes.split(|byte| *byte == 0).collect();
    manifests.len() == names.len()
        && manifests.into_iter().zip(names).all(|(manifest, name)| {
            manifest.len() <= 65536
                && serde_json::from_slice::<Value>(manifest)
                    .is_ok_and(|value| value["name"] == name && value["version"] == PINNED_VERSION)
        })
}

pub(in crate::host::engines) fn recheck(
    app: &App,
    root: &Root,
    target: &WslTarget,
    selection: &WslSelection,
    engine: &mut wsl::EngineProbe,
) -> Result<()> {
    let Some(repair) = &selection.bun_repair else {
        return Ok(());
    };
    if engine.source == "app-managed"
        || engine.version.as_deref() != Some(PINNED_VERSION)
        || !verified(target, selection.executable(), repair)
    {
        return Ok(());
    }
    let host = app.lock()?;
    host.bun_update.require_available(&root.environment)?;
    let mut current = wsl_selection(&host.db, root)?;
    if &current == selection {
        current.bun_repair = None;
        current.save(&host.db, root)?;
        engine.error = None;
    }
    Ok(())
}

pub(super) fn update(app: &App, scope: ReleaseTarget, plan: Plan) -> Result<Json<Value>> {
    let target = plan
        .root
        .wsl()?
        .ok_or_else(|| ApiError::bad("Choose a glibc WSL workspace"))?;
    let current_version = target
        .omp_version(&plan.selected)
        .map_err(|_| ApiError::conflict("Could not start the reviewed WSL OMP launcher"))?;
    let fresh = detect(&target, &plan.root, &plan.selected, &current_version);
    if fresh.as_ref().is_none_or(|current| {
        current.repair != plan.repair
            || current.entry != plan.entry
            || current.ownership != plan.ownership
            || current.version != plan.version
    }) {
        return Err(ApiError::conflict(
            "The WSL Bun installation changed. Check releases again before updating.",
        ));
    }
    let (mut selection, previous_repair) = {
        let host = app.lock()?;
        let mut selection = wsl_selection(&host.db, &plan.root)?;
        if host.stopping
            || !scope
                .root(&host.db)?
                .is_some_and(|root| plan.matches_root(&root))
            || selection.executable() != plan.selected
        {
            return Err(ApiError::conflict(
                "The selected WSL execution root or launcher changed",
            ));
        }
        let previous_repair = selection.bun_repair.replace(Box::new(plan.repair.clone()));
        selection.save(&host.db, &plan.root)?;
        (selection, previous_repair)
    };
    if let Some(reason) = install_pin(&target, &plan)? {
        selection.bun_repair = previous_repair;
        selection.save(&app.lock()?.db, &plan.root)?;
        return Err(ApiError::conflict(reason));
    }
    let version = target.omp_version(&plan.selected).ok();
    if version.as_deref() != Some(PINNED_VERSION)
        || !verified(&target, &plan.selected, &plan.repair)
    {
        return Err(ApiError::conflict(REPAIR_MESSAGE));
    }
    selection.bun_repair = None;
    let host = app.lock()?;
    selection.save(&host.db, &plan.root)?;
    Ok(Json(json!({"engine":wsl::EngineProbe {
        path: plan.selected, version, error: None, source: if selection.executable() == "omp" {
            "external WSL installation"
        } else { "configured WSL path" }, environment: plan.root.environment,
    }})))
}

fn install_pin(target: &WslTarget, plan: &Plan) -> Result<Option<&'static str>> {
    let names = packages(&plan.repair.platform).map(|name| format!("{name}@{PINNED_VERSION}"));
    let script = r#"
        set -eu
        bun=$1 launcher=$2 entry=$3 modules=$4 digest=$5 manager_digest=$6 registry=$7
        shift 7
        command -v flock >/dev/null && command -v timeout >/dev/null || { printf '%s' unsupported; exit 0; }
        exec 9<"$modules/.."
        flock -n 9 || { printf '%s' locked; exit 0; }
        config=$(mktemp /tmp/omp-gui-bun-XXXXXXXX.toml)
        trap 'rm -f -- "$config"' EXIT
        printf '[install.scopes]\n"@oh-my-pi" = "%s"\n' "$registry" > "$config"
        flag=--config=$config
        bin=$("$bun" pm bin -g "$flag" 2>/dev/null)
        bin=$(readlink -f -- "$bin")
        listing=$("$bun" pm ls -g "$flag" 2>/dev/null)
        fingerprint=$(printf '%s' "$listing" | sha256sum)
        current_manager=$(sha256sum < "$bun")
        if [ "$bin/omp" != "$launcher" ] || [ "${fingerprint%% *}" != "$digest" ] ||
           [ "${current_manager%% *}" != "$manager_digest" ] || [ "$(readlink -f -- "$launcher")" != "$entry" ]; then
            printf '%s' changed
            exit 0
        fi
        if timeout -k 5 120 "$bun" install -g --no-cache --ignore-scripts "--registry=$registry" "$flag" "$@" >/dev/null 2>&1; then
            printf '%s' installed
        else
            printf 'failed:%s' "$?"
        fi
    "#;
    let output = target
        .guest_output(
            "/bin/sh",
            &[
                "-c",
                script,
                "omp-gui",
                &plan.repair.manager,
                &plan.repair.launcher,
                &plan.entry,
                &plan.repair.modules,
                &plan.ownership.listing_digest,
                &plan.ownership.manager_digest,
                REGISTRY,
                &names[0],
                &names[1],
                &names[2],
            ],
            "WSL Bun update",
            Duration::from_secs(140),
        )
        .map_err(|error| {
            let status = if error.kind() == io::ErrorKind::TimedOut {
                StatusCode::GATEWAY_TIMEOUT
            } else {
                StatusCode::CONFLICT
            };
            ApiError(status, REPAIR_MESSAGE.into())
        })?;
    match output.as_slice() {
        b"installed" => Ok(None),
        b"changed" => Ok(Some(
            "The WSL Bun installation or its registry configuration changed. Check releases again before updating.",
        )),
        b"locked" => Ok(Some(
            "Another update still holds the WSL Bun package tree. Check releases again when it finishes.",
        )),
        b"unsupported" => Ok(Some(
            "This WSL environment needs flock and timeout for an in-place update. Use the original manager or select the app-managed pin.",
        )),
        b"failed:124" | b"failed:137" => {
            Err(ApiError(StatusCode::GATEWAY_TIMEOUT, REPAIR_MESSAGE.into()))
        }
        _ => Err(ApiError::conflict(REPAIR_MESSAGE)),
    }
}
