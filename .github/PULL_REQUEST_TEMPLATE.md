<!-- 标题格式：<type>: <中文描述>，如 feat: 清理支持多会话 -->

## 动机

<!-- 为什么做这个改动？关联 issue 请用 Fixes #N -->

## 改动点

-

## 安全自检（触碰 clean / 数据路径时必填）

- [ ] 不新增对 `db_storage/**`、`Backup/**`、密钥与配置的写路径
- [ ] 清理候选仍限于白名单前缀（`msg/*`、`cache/`、`temp/`、`business/`）
- [ ] 已检查实际路径和文件名，确保输出不会写入微信数据目录
- [ ] 已为新行为添加测试，平台专属断言使用相应的 `#[cfg]` 条件

## 验证

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

- [ ] 本地检查通过。涉及 Windows 或 Linux 专属代码时，已说明验证平台和仍需 CI 验证的部分
- [ ] JSON 输出契约如有变更，已在 [skill 仓库命令参考](https://github.com/liusheng22/skills/tree/main/skills/wxkit) 同步，并在 CHANGELOG 注明
