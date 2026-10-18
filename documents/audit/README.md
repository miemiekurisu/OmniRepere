# OmniRepere GUI v1.4 — 正式签发交付包

**2026-10-15｜状态：产品与技术设计签发；实现验收未完成。**

依据用户 2026-10-15 的明确决定，D01–D04 已全部关闭：

- D01：同一个搜索窗口内嵌 Advanced Surface，禁止第二独立搜索窗口。
- D02：packaged MSIX 唯一正式发行；unpackaged/self-contained 用于开发、调试和测试。
- D03：Windows 10 build 19041 及以后（包括 Windows 11）；19041 需实测，且该旧 OS 已停止官方维护。
- D04：GUI Private Bytes 常态 40 MB 目标、80 MB 硬上限；实测不达标时提出报告，需用户批准才能调整。

## 包内角色

- `documents/OmniRepere_GUI_唯一权威设计文档_v1.4.md`：**唯一 GUI 权威文件（SIGNED）**。
- `guides/OmniRepere_WinUI3_设计开发指南_v1.4.md`：从属实施指南，无独立规范效力。
- `reports/OmniRepere_GUI_代码审计报告_2026-10-15.md`：原审计证据与修复事项，不作为第二设计权威。
- `evidence/`：前轮逐行规则扫描结果、文件覆盖清单、重现实用脚本。

本包**不包含**旧 v1.3、旧 ADR、或候选 rc1 文档。原仓库需要手动按路径替换唯一权威文件，再删除或归档旧权威；本次未改用户 Git 仓库。源码 P0/P1 尚未修复，未通过 Windows 10 19041 实机、MSIX 安装或内存验收。
