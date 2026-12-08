# A0 transcripts

`acp-s1.jsonl` to `acp-s4.jsonl` are the engine probe's raw ACP transcripts
(`review\workbench\a0-run-20261207-1715\acp-s*.jsonl`, On-call, 2026-12-07): claude-agent-acp
0.115.1 over ACP v1 against a local model (qwen/qwen4-35b-a3b at 262,144 tokens, no key).
FINDINGS.md in that folder says what each run did: S1 read, delete, `/compact` and
`/compact <instructions>`; S2 one plain turn; S3 the SDK's own compaction near 262K; S4 two
engine runs in a folder with a hostile project setup (the S5 probe).

Changed from the raw files, nothing else:
- The client's own lines (`> `) keep only `jsonrpc`, `id` and `method`: the prompts of S3 were
  about 75K tokens of repository source each.
- Lines the probe cut at 8,000 bytes are dropped (two `available_commands_update` lines per run);
  a cut `> session/prompt` line keeps its method.
- The run folder `C:\Users\<user>\splitkeeb\review\workbench\a0-run-20261207-1715` is `C:\a0`
  (and `C--a0` in its key form); the rest of the user's folder is `C:\dev` or `C:\Users\me`.

`hideout_acp::scenario::from_transcript` reads them; `tests/transcripts.rs` replays them through
`hideout-fake-acp`. Set `HIDEOUT_A0_DIR` to the run folder to replay the raw files as well.
