# Architecture

唯一权威架构基线：`documents/PersonalSearch_唯一权威架构设计与分期开发路线_v1.3_2026-09-07.md`

- 当前阶段（2026-09-19）：Phase 0–3 后端能力全部落地；Phase 4 的 photo/video
  scale 主链路（preview cache、subtitle sidecar、ADR-HEAVY-001 heavy lanes）已工作；
  4C/4D（层级检索、自适应细化）未开始。
- 进程形态：ADR-EXEC-002 拆分 `personal-indexd` + `personal-queryd`（IPC v0.8）；
  `personal-searchd` monolith 仍在 workspace。
- 已知后置项：NTFS `FSCTL_ENUM_USN_DATA` 快速卷枚举（§12.1，Windows 当前走
  §12.2 portable walk）；macOS 原生扫描/FSEvents 原生路径；Legacy Office 解析
  （§27.4，对象元数据 only 是有意决策）；GUI（1G，产品后置）。
- 架构变更须通过 ADR 修订该文档，禁止在业务代码中形成平行架构。
