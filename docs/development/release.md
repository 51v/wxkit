# 发布流程

[文档目录](../README.md)

发布前，确认 `main` 分支上的目标提交已通过 macOS、Windows 和 Linux 的 CI 检查。

## 1. 准备

```sh
# 使用与 CI 相同的工具链，检查格式、代码和测试
rustup update stable
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo test -- --ignored  # 需要允许回环监听
```

## 2. 版本号与变更记录

1. `Cargo.toml` 升版本（新增能力升 minor，修复升 patch），`cargo build` 刷新 `Cargo.lock`。
2. 同步 `server.json` 的顶层 `version`、`packages[0].version` 和 `Dockerfile` 的 `WXKIT_VERSION`，均不带 `v`。
3. 将 `CHANGELOG.md` 中本次发布的条目归入对应版本，日期为发布日。Release 自动提取该节。只保留有内容的分类，涉及兼容性变化、破坏性变更或升级操作时写明影响和处理方法。
4. 检查 [skill 仓库](https://github.com/liusheng22/skills/tree/main/skills/wxkit) 的
   `references/cli-reference.md` 是否与本次发布的命令、参数和 JSON 字段一致。

## 3. 提交并创建版本标签

```sh
git status --short --untracked-files=all
git add Cargo.toml Cargo.lock server.json Dockerfile CHANGELOG.md
# 逐项确认源码、资源、测试、文档和脚本，按实际路径 git add，尤其检查 ?? 新文件
git status --short --untracked-files=all
git diff --cached --check
git diff --cached
# 确认暂存区内容完整且不含密钥、快照等本地数据后再提交
git commit -m "chore(release): vX.Y.Z"
git push origin main
# 等三平台 CI 检查通过，并确认 HEAD 指向该提交
git tag vX.Y.Z && git push origin vX.Y.Z
```

## 4. Release 工作流（自动）

1. `release.yml` 要求标签等于 `v` 加上 Cargo 包版本，且 `server.json` 两处版本均与包版本一致。任一不符立即失败。
2. macOS、Linux、Windows 并行运行测试、构建并上传 Actions 产物。三端全部通过后才进入发布作业。
3. 汇总四个压缩包并生成一份 `SHA256SUMS`。将压缩包、清单和两个安装脚本上传到 GitHub Release 草稿，全部成功才公开。上传中断可重跑并覆盖草稿附件，已公开的版本禁止覆盖。
4. 公开后用清单中的两个 macOS 哈希更新 `liusheng22/homebrew-wxkit` 里的 formula。缺少 `HOMEBREW_TAP_TOKEN` 或 `HOMEBREW_TAP_REPO` 时会记录并跳过。

## 5. 发布到 crates.io 与 MCP Registry（手动）

GitHub Release 公开后再做这两步。Registry 校验 Cargo 包归属时需要包已发布，顺序不能反。两处都不会由 `release.yml` 自动完成。

### crates.io

1. 确认 `README.en.md`（`Cargo.toml` 的 `readme` 字段）保留可见的 `mcp-name: io.github.liusheng22/wxkit` 文本行。crates.io 会把 HTML 注释从渲染结果里去掉，注释形式对 Cargo 包无效。
2. `cargo publish --dry-run` 检查打包内容，通过后 `cargo publish` 正式发布。凭证用 `CARGO_REGISTRY_TOKEN` 或本机 `cargo login` 提供，不要写进仓库。
3. 验证：crates.io 页面显示新版本，且 `cargo install wxkit --version X.Y.Z` 能安装。

### MCP Registry

1. 确认 `server.json` 顶层 `version` 与 `packages[0].version` 均等于 Cargo 包版本，`description` 不超过 100 字符，`_meta` 里的 `tools` 与 `wxkit mcp` 的 `tools/list` 一致。已发布的版本号不能修改，升级只能发新版本。
2. 安装 `mcp-publisher`：`brew install mcp-publisher`，或从 [registry releases](https://github.com/modelcontextprotocol/registry/releases) 下载对应平台二进制。可先运行 `mcp-publisher validate` 本地校验。
3. `mcp-publisher login github` 完成设备码登录（需对 `io.github.liusheng22/` 命名空间有权限），然后 `mcp-publisher publish`。在 GitHub Actions 中自动化时用 `mcp-publisher login github-oidc`，无需存放令牌。
4. 验证：`curl "https://registry.modelcontextprotocol.io/v0.1/servers?search=io.github.liusheng22/wxkit"` 返回新版本。登录生成的令牌文件只留在本地，不要提交。

## 6. 发布后验证清单

- [ ] Release 页产物齐全：三平台 4 个压缩包 + 1 份 SHA256SUMS + 2 个安装脚本
- [ ] 下载四个压缩包和清单，在同一目录运行 `shasum -a 256 -c SHA256SUMS`，安装后检查 `wxkit --version`
- [ ] tap 仓库 formula 的 version/sha 与 Release 一致
- [ ] 在临时目录设置 `INSTALL_DIR` 和 `WXKIT_VERSION=vX.Y.Z`，分别运行 `bash scripts/install-wxkit.sh` 和 `scripts\install-wxkit.cmd`。Windows 测试时设置 `WXKIT_NO_PATH_MODIFY=1`。确认篡改压缩包后安装失败，旧版仍可用。
- [ ] 使用已授权的本机数据验证只读查询，运行 `wxkit storage summary --media-only`
- [ ] crates.io 页面显示新版本，`cargo install wxkit --version X.Y.Z` 可安装
- [ ] MCP Registry 搜索返回新版本，且 `server.json` 的工具列表与 `tools/list` 一致

## 7. 常见问题

| 现象 | 处置 |
| --- | --- |
| CI 的 clippy 报本地没有的 lint | 运行 `rustup update stable` 后复查。仅在 Windows 上启用的代码需在对应平台验证 |
| Homebrew 步骤被跳过 | 检查仓库 secrets `HOMEBREW_TAP_TOKEN` / `HOMEBREW_TAP_REPO` |
| tap formula 与 release 不一致 | 核验已发布的 `SHA256SUMS`，用 `bash scripts/generate-homebrew-formula.sh vX.Y.Z <arm64_sha256> <x64_sha256>` 重新生成并更新 tap |
| Registry 报 `Registry validation failed for package` | 检查 `README.en.md` 里 `mcp-name:` 必须是可见文本，不能是 HTML 注释；名称与 `server.json` 完全一致 |
| Registry 报无命名空间权限 | 用对 `io.github.liusheng22/` 有权限的 GitHub 账号执行 `mcp-publisher login github` |
| 版本已存在或版本不一致 | 已发布版本不可覆盖；升版本并同步 `Cargo.toml`、两处 `server.json`、标签后再发 |
