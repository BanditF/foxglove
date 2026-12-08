# Third-party notices for hideout-acp

`hideout-acp` itself is MIT (the repo's [LICENSE](../../LICENSE)), written clean-room from the
Agent Client Protocol specification and the public crate documentation.

## agent-client-protocol (Rust crate, linked)

- Source: https://github.com/agentclientprotocol/rust-sdk (crates.io `agent-client-protocol`, major 5)
- Licence: Apache License 2.0
- Copyright 2025 Zed Industries, Inc. and contributors

Licensed under the Apache License, Version 2.0 (the "License"); you may not use this file except
in compliance with the License. You may obtain a copy of the License at
http://www.apache.org/licenses/LICENSE-2.0. Unless required by applicable law or agreed to in
writing, software distributed under the License is distributed on an "AS IS" BASIS, WITHOUT
WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.

Its own dependencies are permissive and listed by `cargo deny` and `scripts/check_hub_deps.py`.

## Claude Agent engine (not linked, not distributed)

`engines/claude-agent-acp/` records the pinned engine: `claude-agent-acp` 0.115.1 (Apache-2.0,
Copyright 2025 Zed Industries, Inc. and contributors) in its standalone Windows build, which
carries Anthropic's Claude binary (proprietary, governed by Anthropic's Commercial Terms of
Service). Neither is in this repo or in any installer we make: On-call places the pinned release
on the PC, and the Workbench runs it unmodified as a separate process over ACP, with the user's
own API key. No claude.ai sign-in is offered.
