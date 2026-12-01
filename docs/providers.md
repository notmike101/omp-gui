# First-run OMP provider setup

Use OMP 19.3.0. Windows roots use the host-selected native executable. WSL roots use `omp` from the selected distro under its default user, matching the session launch. Build a command factory that returns the same base command each time, with the workspace as the working directory and the same environment as the future RPC process. Set a named profile through `OMP_PROFILE` when appropriate. Keep operation-specific arguments and stdio out of the factory.

## Host integration

1. Call `ProviderSetup::inspect(&omp)` before starting a fresh engine. It gets the effective agent directory from `omp config path` and asks OMP for the available chat models with `omp models ls --kind chat --json`. Run the blocking setup operations away from the UI thread.
2. If `models` is empty, prompt for an OpenAI-compatible endpoint or offer interactive OMP login. If inspection returns an error, show it and let the user retry. Use the returned `agent_dir` to locate the affected configuration if needed.
3. For a custom endpoint, enter the API base URL. Use a new API key or choose **Endpoint requires no API key**. Enable discovery or specify a fallback model ID with its context window and maximum output tokens. Call `ProviderSetup::save_custom(&omp, &custom, api_key)`. Use the same operation to rotate the key. Call `ProviderSetup::remove_custom(&omp)` to remove the GUI-owned provider and key. Both operations return refreshed setup state.
4. Pass the selected `ModelChoice.selector` as the value of `--model` on the first fresh `--mode rpc-ui` launch. The selector includes the provider and full model ID. Resume existing sessions through the host's existing session restore path.

`ProviderSetup` exposes `agent_dir: PathBuf` and `models: Vec<ModelChoice>`. A model choice serializes exactly three fields, `provider`, `id`, and `selector`. The endpoint URL stays out of the returned state. `CustomProvider` takes `base_url` and `model_id` as strings and `context_window` and `max_tokens` as `u32`. The key is a separate borrowed input and has no field in the returned state. Keep it in a masked field and clear the input buffer after save.

With **Discover additional models from the API endpoint**, OMP uses its `openai-models-list` discovery mode and requests `<API base URL>/models`. For example, enter `http://127.0.0.1:11434/v1` when the endpoint serves `/v1/models`. Leave the fallback model blank to use the discovered catalog alone. If OMP returns no usable chat model during that save, the GUI restores the previous configuration. An explicit fallback remains available if discovery yields no models. OMP manages its discovery cache. Use **Check selected model** to verify that the endpoint accepts a request to a specific model. [Pinned OMP model configuration](https://github.com/can1357/oh-my-pi/blob/v19.3.0/docs/models.md#allowed-authdiscovery-values)

For built-in providers, use the provider sign-in terminal in the selected workspace. It runs the selected OMP executable with `login` under the same profile environment. OMP loads provider extensions from that environment and can open the workstation browser. Follow OMP's prompts and refresh the model catalog after it exits. Paired browsers need both Admin and Terminal permission to start a sign-in terminal.

Discover providers under **Stored OMP accounts**, select an available provider, and choose **Sign in to selected provider** to open the OMP terminal directly with that provider selected. The terminal shows the provider and execution root. The general **Provider sign-in** action opens OMP's full chooser.

On a fresh profile with no usable model, start with the general **Provider sign-in** action or configure a custom endpoint. OMP 19.3.0 needs a usable model to start the account-management RPC process. The terminal chooser works before a model is configured.

Use **Providers → Stored OMP accounts** to discover sign-in providers, enter an OMP provider ID and list its accounts. Review the account and target before removing a credential. This uses OMP 19.3.0's `get_login_providers`, `get_logout_accounts` and `logout` through a temporary RPC process in the selected root. A paired browser needs Admin permission. The account replies contain identities and credential IDs without key or token values. OMP can disconnect the grant at the provider. The result shows whether another credential source is still available or the provider failed to confirm disconnection. Refresh the account list and model catalog after removal. Use the OMP terminal's `/logout` menu for a provider that offers separate local sign-out and disconnection actions.

Account removal rechecks the execution root, selected launcher, OMP agent directory and listed account metadata. If the reviewed account no longer matches, list accounts again. OMP owns the credential store and commits the removal. A CLI or broker can still change its store independently between OMP's listing and removal calls.

## Connection check

`POST /v1/providers/check` takes the registered root and the exact selector from the catalog.

    {"workspace_id":"…","root_id":"…","model":"provider/model","confirmed":true}

A successful response is `{"ok":true,"model":"provider/model"}`. Confirmation should explain that the check sends a small model request and may incur provider charges. The check runs OMP in JSON print mode with a fixed prompt, a fixed system prompt, and a short runtime limit. It disables session persistence, automatic resume, tools, MCP, extensions, project instructions, skills, rules, title generation, OMP retry recovery, and model fallback. Success requires a completed response from the exact provider and model in the catalog. HTTP responses contain no generated text, provider endpoint, credential, or raw upstream diagnostic.

The selected root determines the profile and engine for the catalog, custom provider lifecycle, and connection check. A WSL response reports the Linux agent path. For WSL writes, the GUI locates config files through the selected distro's UNC share after checking the Linux directory. It stages and replaces files inside the distro under the config owner, with mode `0600` and the replacement bytes on standard input. Linux paths that lack a safe UNC representation or private file permissions return an error.

## Configuration and credentials

OMP 19.3.0 prefers `models.yml` over `models.yaml` in the effective agent directory and migrates legacy `models.json` when the YAML files are absent. The GUI edits the active YAML file, using `models.yml` on a fresh setup. It preserves unrelated YAML keys and values. The YAML serializer can change formatting, comments, and anchor notation.

The GUI reserves `omp-gui-custom` and identifies its entry by the fallback model name or, for discovery alone, a top-level `x-omp-gui-custom-owner` setting. OMP ignores that key. The provider uses OMP's `openai-completions` API and either `apiKey` or `auth: none`. Reopening the panel restores the fallback model, any configured limits, and the discovery and authentication controls. The endpoint URL and key stay out of the response. Enter the endpoint URL again when changing or rotating its configuration.

**Credential storage warning. The custom API key is stored in plaintext in the active models YAML file.** Use an agent directory with private permissions. Anyone who can read the file can read the key. The API key is passed separately from the endpoint URL and never placed on the command line or included in setup results or errors. OMP resolves `apiKey` as an environment lookup with literal fallback, so avoid a key that matches a populated environment variable name. The GUI rejects OMP's `!command` syntax. Use HTTPS for a remote endpoint that carries credentials.

The module serializes concurrent GUI edits, validates the original configuration with OMP, stages and syncs the replacement beside it, and replaces the file atomically. It rechecks OMP's resulting model catalog and attempts to restore the previous bytes when verification fails, provided the file still matches its write. OMP's catalog command uses its online-if-uncached mode and may make its own catalog or configured-provider discovery requests.

The pinned upstream checkout defines these behaviors in `docs/models.md`, `packages/coding-agent/src/config/models-config.ts`, `config/model-registry.ts`, `config/resolve-config-value.ts`, `cli/config-cli.ts`, `cli/models-cli.ts`, `commands/auth.ts`, `commands/login.ts`, and `main.ts` under `packages/coding-agent/src/`.

## Build and verification

Export the module with `pub mod providers;`. Add `serde_yaml_ng = "0.10"` and `url = "2"` as direct dependencies. The module uses the existing `fs2`, `serde`, `serde_json`, and `uuid` dependencies and the existing `tempfile` development dependency.

Set `OMP_GUI_PROVIDER_TEST_OMP` to the absolute path to the pinned executable and run `cargo test providers::tests`. The executable test uses a temporary home and agent directory, a synthetic key, and a reserved example endpoint. It exercises empty setup, custom model registration, a real `rpc-ui` `get_state` response, key rotation, and removal.

The connection test uses a disposable loopback synthetic provider and checks both a successful stream and a rejected request. With `OMP_GUI_PROVIDER_TEST_OMP` set, run `cargo test --lib pinned_omp_connection_check`.

The WSL provider sign-in fixture also verifies OMP's extension-contributed OAuth chooser, credential persistence across processes, and local `/logout` using a loopback issuer. [Run the WSL OAuth fixture](wsl.md#reproduce-a-real-prompt-and-resume-in-wsl).
