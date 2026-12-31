# Contracts

What the parts of Control Spawn 2 send each other, as [JSON Schema](https://json-schema.org). A plugin in any language can check itself against these files.

| File | What it describes |
|---|---|
| `light@1.schema.json` | The state of a lamp, and the arguments of `set` |
| `battery@1.schema.json`, `pointer@1.schema.json`, `network@1.schema.json`, `appliance@1.schema.json` | The state of a battery, a mouse, a router and a fryer. Only readings so far |
| `switch@1.schema.json` | The state of a plug, and what `switch.off` carries. Nothing turns a plug on |
| `zones@1.schema.json` | Which parts of a device have how many lights. Their colours come with `zones.colors` |
| `plugin.schema.json` | A plugin's `plugin.json` |

The Rust types are written by hand for now, and a test compares them with these files. Generating them, as the [plan](../docs/rust/crates-and-ci.md) says, pays off when there are more contracts.

The host checks more than a schema can say, for example that the folder has the plugin's name. A manifest that fits the schema can still be refused.
