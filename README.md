# Bond

Minimal LLM harness in Rust. Structure:

- `bond_lib` core agent primitives + LLM impls
- `bond_if` interfaces / frontends

## Example config

```json
{
    "api_key": "<OPENROUTER_API_KEY>",
    "model": "z-ai/glm-5.3",
    "max_tokens": "10000",
    "temperature": "0.7",
    "reasoning_effort": "high",
    "providers": "provider/slug,other/provider",
    "allow_fallbacks": "false",
    "do_not_retain": "true"
}
```

## bond_if `print` mode

One-shot agent run: takes user text, runs one LLM cycle, prints every message as a JSON line.

```
bond_if print "text" [--eol EOL] [--functions a,b,c] [--session PATH] [--config PATH]
```

- `text` user message sent to the agent
- `--eol` line ending appended to each JSON line (default `\n`)
- `--functions` comma-separated paths to executables; called as `path args...`, stdout returned as function result
- `--session` JSON session file; loaded if exists, saved after run
- `--config` JSON config file