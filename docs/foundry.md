# Set up Azure Foundry assistance

Use a deployment that supports the Azure OpenAI v1 Chat Completions API and bearer API-key authentication. Check your deployment in the [Foundry portal](https://ai.azure.com/) under **Models + endpoints**. Copy the resource endpoint and the exact deployment name. A deployment can have a name different from its underlying model. The examples below use a fictional resource and deployment. Chaosys has no bundled subscription or Azure credentials.

## Recommended workflow

Run `chaosys start` and choose **4** for local source inspection and optional model guidance. Choose **3** to omit source inspection. Read the [privacy choices](onboarding.md#privacy-first-start) before approving a request. The planner uses your configured model and reasoning effort. It sends one bounded prompt for both candidate selection and fault ordering. Unsupported projects get advisory guidance instead. Invalid answers, missing credentials and connection failures leave the local path available. No automatic retry or additional model request follows. Reuse saved YAML for repeat runs without paying for planning again.

## Configure once per user

Run `chaosys config ai`, or choose **Configure optional AI** from `chaosys home`. Answer the prompts.

| Setting | Example | Notes |
| --- | --- | --- |
| Resource endpoint | `https://my-resource.openai.azure.com` | Also accepts `https://my-resource.services.ai.azure.com/openai/v1/`. Use the resource root or v1 base URL. |
| Deployment | `my-gpt-6-luna` | Use the deployment **name** from Foundry. |
| Reasoning effort | `low` | Press Enter to omit the field. Choose only a value your deployment supports. |
| Key | Hidden prompt or `CHAOSYS_AI_KEY` | Never enter the key as a command argument or in a repository file. |

The client appends `/openai/v1/chat/completions` to the resource root. It sends `model`, `messages`, a 4096 completion-token ceiling and optional `reasoning_effort`. The CLI accepts `none`, `minimal`, `low`, `medium`, `high` and `xhigh`. Model support varies. Start with the default and choose low for quick setup if supported. The timeout is 150 seconds. Live requests may incur Azure charges.

- On macOS and Linux, configuration lives under `$XDG_CONFIG_HOME/chaosys` or `~/.config/chaosys`. Answer **y** to enter a key without echo and store it in `ai.key` with owner-only permissions. The key file is **plaintext** and bound to its endpoint. The directory must be private and its path must be free of symbolic links. Select **n** when reconfiguring to remove the saved key and use an environment variable.
- On Windows, the profile lives under `%APPDATA%\\chaosys`. During interactive use, a live request prompts for the key without echo if the environment variable is absent. The CLI does not save the key on Windows.
- In CI, supply `CHAOSYS_AI_KEY` through the runner's secret manager. It takes precedence over a saved key. The separate legacy mode activates if either `CHAOSYS_AI_MODEL` or `CHAOSYS_AI_URL` is set. That mode ignores the profile, requires a model for previews and needs all three environment variables for live requests. Clear both legacy variables to return to Foundry settings.

Run `chaosys config show` to check the effective configuration. It never prints the saved API key. Use only a trusted account, environment and installation directory.

## Use an existing deployment from the environment

Set `OPENAI_API_ENDPOINT` to the Azure resource root, Azure v1 base URL or `https://api.openai.com/v1`. Set `OPENAI_MODEL_NAME` to the deployment name, for example `gpt-6-luna`, and supply `OPENAI_API_KEY` through your secret manager. Optionally set `OPENAI_REASONING_EFFORT=low`. Verify with `chaosys config show`. Live setup uses structured JSON schema output on these endpoints and the saved Foundry profile. If your deployment lacks support, use the offline wizard.

Legacy URL or model settings take precedence. Otherwise either OpenAI endpoint or model variable selects the environment profile. It requires both settings and never borrows a saved key. Clear these overrides to return to the interactive profile.

Run `chaosys analyze --json` for local hints including file and table names. The scanner checks common manifests, migrations and schema files, including a local `schema.sql` from a reviewed schema-only export. It does not connect to databases. Scope is limited to 8,192 entries, ten directory levels, 128 KiB per inspected file and 8 MiB of content overall. Treat hints as incomplete, especially in monorepos.

Review `chaosys analyze --ai-preview` offline. Running `chaosys analyze --ai` authorizes a live request immediately. The model gets fixed labels and counts plus catalog IDs. It can propose measurable invariants and rank faults. Review this advice before deciding what to test. The verdict always comes from test evidence.

## Review a proposed test

From a supported project with Compose and, optionally, an OpenAPI file, run:

```sh
chaosys discover
chaosys setup --ai-preview
chaosys setup --ai
chaosys plan
chaosys doctor
chaosys test
```

The preview is offline. Interactive AI setup asks before sending. The model receives repository counts, framework and datastore hints, broad categories such as pricing or inventory and numbered options for up to 64 eligible HTTP dependencies and 64 static GET paths. Categories are heuristics. Unknowns appear as `other`. Without an eligible static GET the wizard offers `/` for review. No raw service names, paths, environment values, source, schemas or bodies enter that prompt. Category labels and counts can still reveal business context.

The model may choose indexes and order known fault IDs. The wizard shows the proposed dependency first and suggests a GET. Override either one. Confirm a safe GET, a JSON pointer and its expected synthetic value. Confirm trace forwarding only if your application propagates `x-chaosys-trace`. Choose the full suite for all 12 faults. Review the target and assertions before saving. Running is a separate decision. AI cannot launch containers, provide commands, change expectations or drop checks from the selected suite.

For an existing plan, use `chaosys suggest --preview` and optionally `chaosys suggest`. This sends a smaller ranking request. Use `chaosys setup` for fully offline planning.

## Troubleshooting

A 401 or 403 can indicate a mismatched key, disabled key authentication or network policy. A 404 can indicate a deployment or endpoint mismatch. For a 400, omit the reasoning effort and confirm Chat Completions and token-limit support. Responses-only deployments and Entra-only authentication are outside this client. For invalid JSON, a timeout or an unsupported proposal, continue offline. The test suite exercises a mock transport and offline previews. Compatibility with your particular Luna deployment requires a live request.

## Prioritize a suite

Use [suite advice](suites.md#draft-missing-checks) for projects with several dependencies. It uses the same configuration and can select different assertions from one GET. Use `chaosys suite advise --ai --review` to review and save suggestions in one session. The preview is offline. Only use `--ai --json` when you intend to authorize a request without an interactive prompt.
