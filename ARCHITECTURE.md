# Architecture

唯一权威架构基线：`documents/PersonalSearch_唯一权威架构设计与分期开发路线_v1.4_2026-09-23.md`

- 当前阶段（2026-10-04）：Phase 0–3 后端能力全部落地，进入 B0（架构收口）：
  merge 收口（LogMergePolicy + Omni hard bounds + 同步测量）已完成；Phase 4 的
  photo heavy lane、preview cache、subtitle sidecar 已工作；4B single-demux fan-out
  （keyframe/内嵌字幕/音频统一一次提取）已实现；4C v1（scene/chapter section 标签层，
  ADR-HIER-001）与 4D v1（bounded deterministic rerank）已实现。
  4C v2 的粗层召回/细层按需扩展仍后置。
- 进程形态：ADR-EXEC-002 拆分 `personal-indexd` + `personal-queryd`（IPC v0.8，
  生产 authority）；legacy `personal-searchd` 已收口为兼容 launcher，仅监督
  split 进程，不承载引擎逻辑。
- Windows 文件系统：NTFS MFT fast path（`FSCTL_ENUM_USN_DATA`）已实现并经真实卷
  验证（v1.4 §12.1）；`FSCTL_READ_USN_JOURNAL` 增量已接入 indexd（v1.4.1：
  cursor 持久化 + 重启 catch-up 闭环完成）；portable long-path 扫描
  （FindFirstFileExW + verbatim path）与双进程 IndexGenerationPublished 已有
  代码与查询面测试。
- 已知后置项：macOS 原生扫描/FSEvents 原生路径；Legacy Office 解析（§27.4，
  对象元数据 only 是有意决策）；4C v2 粗层召回/细层按需扩展；B3 判定集驱动的
  ranking-profile v1；GUI 完整产品验收。
- 架构变更须通过 ADR 修订该文档，禁止在业务代码中形成平行架构。
