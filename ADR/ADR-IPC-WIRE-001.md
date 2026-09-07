# ADR-IPC-WIRE-001 — IPC Wire Format 冻结（endian / payload codec / golden vectors）

状态：Accepted
日期：2026-09-07
关联：权威文档 §8.3.1（Wire Format 冻结）

## Problem

权威文档早期版本未约定 IPC 帧端序与 payload codec 的版本配置。多平台（Windows/macOS/Linux）与多客户端（CLI/GUI/第三方）并存时，端序或 codec 被静默改变会导致互操作破坏且难以定位。

## Baseline（当前实现）

```text
帧布局:   magic(4 raw bytes) | protocol_major(u16) | protocol_minor(u16)
          | message_type(u16) | request_id(u64) | payload_length(u32)
端序:     所有定宽整数字段 Little Endian
payload:  postcard v1（serde），序列化配置随 crate 版本冻结
传输:     interprocess 2.x local socket（Windows Named Pipe / Unix UDS）
```

## Candidates

- Little Endian（选定）
- Network Byte Order（大端）

理由：目标平台（x86/x64 Windows/Linux/x64 macOS/Apple Silicon/主流 ARM Linux）全部为小端环境；小端免除本机往返转换；golden vectors 锁死行为。大端仅在网络互通场景有意义，本项目为纯本地 IPC，明确禁止 TCP/对外端口。

## Decision

采用 Little Endian + postcard v1，写入权威文档 §8.3.1。协议测试包含硬编码 golden wire vectors（见 crates/ps-ipc/src/codec.rs golden 测试），三平台 CI 断言同一字节序列。

## Quality / Impact

无性能影响（目标平台均为小端本地传输）；协议继续扩展前先冻结本项避免互操作事故。

## Rollback

端序或 codec 变更必须新开 ADR 并升级 protocol_major。

## License

无新增依赖影响。
