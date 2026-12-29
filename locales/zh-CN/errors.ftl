# ./locales/zh-CN/errors.ftl
# Structured enchi-core errors. Placeholders are data, never translated tokens.

error-missing-home = enchi: 无法确定 ENCHI_ROOT 的主目录
error-invalid-directory = enchi: 无法将工作目录切换到 `{ $path }`
error-invalid-version = enchi: 无效版本 `{ $version }` 已在 `{ $path }` 中被忽略
error-no-local-version = enchi: 此目录未配置本地版本
error-version-not-installed =
    enchi: 版本 `{ $version }` 未安装（由 { $origin } 设定）
    提示: 运行 `enchi install { $version }` 进行安装，或运行 `enchi versions` 查看已安装版本
error-unknown-config-key = enchi: 未知配置键 `{ $key }`
error-invalid-config-value = enchi: 配置键 `{ $key }` 的值 `{ $value }` 无效
error-version-already-installed = enchi: 版本 `{ $version }` 已安装
error-unknown-version = enchi: 没有与 `{ $version }` 匹配的已知版本
error-unsupported-install-target = enchi：无法在此平台上安装 `{ $version }`；Enchi 只安装 CPython 和 PyPy
error-missing-install-version = enchi: 安装操作至少需要一个版本参数
error-checksum-mismatch =
    enchi: `{ $url }` 校验和不匹配（{ $algorithm }）：期望 { $expected }，实际 { $actual }
    提示：未安装任何内容。请重试一次；如果再次出现，请从 `enchi install --list` 中选择其他版本（3.3 及以前的许多版本中，python.org 的校验和与文件不一致）
error-missing-checksum =
    enchi: 无法获取 `{ $source }` 的发布方校验和
    提示：Enchi 绝不安装无法校验的下载内容；请从 `enchi install --list` 中选择其他版本
error-io = { $message }
error-self-update-portable = enchi: 自更新仅支持从 `{ $expected }` 启动的便携安装；当前可执行文件是 `{ $current }`
error-self-update-managed = enchi: 此安装由包管理器（{ $source }）管理；请使用以下命令更新：{ $command }
