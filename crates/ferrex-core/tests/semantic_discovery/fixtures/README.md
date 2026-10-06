# Observed planner omission fixture

`super-empty-semantic-plan.json` contains the unchanged content of the actual
`planning/classic_pre_cgi/super` receipt recorded at 2026-10-06T01:11:03Z in the
historical-frozen-v1 phase-one comparison. The original frozen probe used a weaker
planning schema than production: its empty criteria/assumptions response was
structurally accepted there, while production requires at least one criterion.

- Receipt action SHA256: `9aa4ab218a325c43677f77733331d392633b9780812d846d4b59283b8499f832`
- Original manifest SHA256: `d79df01135da614b70bf488abb41d5bc3a00a7653058d869d1af3ad2ed9cc4fb`
- Exact response-content SHA256: `39b69a711ff4162006abb2db1d8a845991faa685ac7fb83c6bfc74b191f9316c`

The regression replays only this output through a fake provider and disposable
catalog. It makes no paid calls, alters no original experiment packets, and
establishes rejection/state preservation rather than recommendation quality.
