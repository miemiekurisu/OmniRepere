# ADR-HIER-001 — 4C 分层检索 v1:Scene / Chapter 作为内容索引的标签层

状态:Accepted(2026-09-15)  
依据:唯一权威文档 §71 Batch 4C、§23.3 Segment、§35.2 ContentIndex

## 决策

1. **v1 只落"标签层"**:Scene(`scene-N`)与 Chapter(`chapter-N[:title]`)是
   内容索引中 **segment 级 search doc 的 Section 标签**(INDEXED、无 stored),
   不是独立索引层级。命中仍经既有 parent fold 归到 object。
   - 理由:wire/前端零改动、可增量部署;4C 的"降低全局细粒度索引规模"
     主改造(chunk 扁平化、粗层召回+细层按需)在 v2 评估后执行。
2. **分组依据**:视频 scene 由字幕 cue 时间 gap(≥90 s)切分;文本 chapter
   由 markdown ATX / html h1..h6 标题切分(html 在 html_to_text 中保序
   降为 ATX 行,md/html 共享同一检测器)。
3. **有界性**:SCENE_MAX_SCENES=512、SCENE_MAX_TEXT_CHARS=4096(满则强制
   切场,不截断丢字)、MAX_CHAPTERS=512、SECTION_TITLE_CHARS=64、章体
   > 4×chunk_chars 回退段分块(全部段落保留章标签)。
4. **向后语义**:0/1 标题文本 = 旧 chunk_paragraphs 形状(不 mint section),
   既有全部下游测试零回归。
5. **schema 演进**:ps-search 增加 `section` 字段(v0.2→v0.3)对所有旧索引
   触发开放期 typed 拒绝(tantivy 自检 + `ensure_schema_matches` 纵深
   guard),错误信息指向 rebuild/reindex;**不做**静默 wipe(避免降级期间
   用户投影静默丢失);自动重建编排属 Phase 6。
6. **已知限制(诚实降级)**:ASR/OCR/概念段无时间戳,不入 scene(保持
   flat);Shot 级与 Section DSL 过滤器留 v2。
