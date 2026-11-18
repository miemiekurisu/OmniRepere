# 贡献指南

感谢参与 OmniRepere。

## 开始之前

1. 阅读 `AGENTS.md`：这是本仓库强制的开发规范（逐行审计、100% 单元测试覆盖、有界资源、临时产物只进 `_tmp/`）。
2. 阅读 `ARCHITECTURE.md` 与 `documents/PersonalSearch_唯一权威架构设计与分期开发路线_v1.4_2026-09-23.md`。
3. 架构变更必须先写 ADR（`ADR/`），不要在业务代码中形成平行架构。

## 开发流程

```text
理解目标 → 阅读架构与现有代码 → 设计接口与失败模型 → 实现
→ 逐行审计 → 修复审计问题 → 单元测试 → 覆盖率 → 集成测试
→ 业务场景 → 性能测试 → 跨平台 → 静态检查 → 清理临时文件
```

## 提交前检查

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo nextest run --workspace
```

## 提交信息

使用 Conventional Commits 前缀：`feat(scope): ...`、`fix(scope): ...`、`docs(...)`、`test(...)`、`chore(...)`。

## 许可证

贡献即表示同意以 GPL-3.0-or-later 发布。
