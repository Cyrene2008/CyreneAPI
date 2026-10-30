# 昔枢 CyreneAPI

把散落在各个小工具里的「公共事实」收成一个入口：**时间、天气、语录、地名解析**。
面向 CyTime 时钟、CyreneCompass、点名器、脚本这类调用方，不是教学专用件。

Rust 单二进制 `xishu`，axum 0.8 + tokio，无数据库、无账号、不写 cookie，**只读、无状态**。

- 默认监听 `127.0.0.1:9094`（CyQuote 占 9093）
- 数据与配置放在二进制同目录：`config.json` + `data/`
- 接口文档：`GET /v1/openapi.json`（手写 OpenAPI 3.1，已编译进二进制）

## 目录结构

```
CyreneAPI/
├── Cargo.toml
├── .gitignore
├── config.example.json        # 配置样例（首次启动会自动生成 config.json）
├── assets/openapi.json        # OpenAPI 3.1，include_str! 打进二进制
├── www/                       # 落地页构建产物（不入库，由 CyreneAPIWeb 构建后拷入）
├── data/
│   ├── places.jsonc           # 地名索引（必需；缺失则启动失败）
│   └── quotes.jsonc           # 语录库（缺失则 quote 模块自动关闭）
├── src/                       # config / error / cache / ratelimit / place / state / web / modules
├── scripts/
│   ├── gen_places.py          # 从小米公开接口抓取并生成 data/places.jsonc
│   ├── smoke.sh               # 本地冒烟（断言式 curl）
│   └── xishu.service          # systemd 单元
└── tests/
    ├── api.rs                 # 集成测试（本地起服务 + mock 上游，离线可跑）
    └── fixtures/              # 真实小米天气 / 地名搜索响应录制
```

## 编译与运行

```bash
cd /CyreneProject/CyreneAPI

cargo build --release          # 产物 target/release/xishu
cargo test                     # 单元 + 集成测试，全部离线
```

程序按**二进制所在目录**找 `config.json` 和 `data/`，与当前工作目录无关。因此部署时
把这三样放在同一目录：

```bash
install -d /opt/xishu
install -m 755 target/release/xishu /opt/xishu/xishu
install -m 644 config.example.json /opt/xishu/config.json   # 或首次启动自动生成
cp -r data /opt/xishu/data
/opt/xishu/xishu
```

- `config.json` 不存在时会用内置默认值生成一份再启动（`listen` 即 `127.0.0.1:9094`）。
- `data/places.jsonc` 缺失、为空、格式错误或含非大陆站点 → **启动失败**并打印具体原因。
- `data/quotes.jsonc` 缺失 → quote 模块自动置 false，不阻塞启动。

systemd（详见 `scripts/xishu.service`）：

```bash
useradd --system --no-create-home --shell /usr/sbin/nologin xishu
chown -R xishu:xishu /opt/xishu
install -m 644 scripts/xishu.service /etc/systemd/system/xishu.service
systemctl daemon-reload && systemctl enable --now xishu
```

`WorkingDirectory`/`ExecStart` 均为 `/opt/xishu`；单元里的 `ReadWritePaths=/opt/xishu`
是给首次生成 `config.json` 留的写权限，其余路径只读。

## 落地页与部署

`/` 以及所有非 `/v1`、非 `/api/v1` 的路径由静态落地页提供。页面本体**不在本仓库**：
它在另一个仓库 **CyreneAPIWeb** 里构建，产物拷进二进制同目录的 `www/`。所以 `www/`
不入库（见 `.gitignore`），服务端只负责把文件回给浏览器。

```bash
# 在 CyreneAPIWeb 里构建，然后把产物拷到部署目录
npm run build
rsync -a --delete dist/ /opt/xishu/www/
systemctl restart xishu
```

`www/` 和 `config.json`、`data/` 一样按**二进制所在目录**定位，与当前工作目录无关。
没有 `www/` 也能正常启动，只是根路径会回 JSON 404。

路径优先级：

| 请求 | 结果 |
| --- | --- |
| `/v1/*`、`/api/v1/*` | API；不存在的 API 路径仍是统一 `{"error":{"code":"not_found",...}}`，不会被 `index.html` 顶掉 |
| `www/` 下真实存在的文件 | 直接返回该文件（`GET` / `HEAD`） |
| 其余路径 | 回落 `www/index.html`，交给前端路由 |

缓存策略：

| 响应 | `Cache-Control` |
| --- | --- |
| `index.html`（含 SPA 回落出来的入口页） | `no-cache`，每次回源校验，部署后立刻生效 |
| `/assets/` 下的构建产物 | `public, max-age=31536000, immutable`（文件名带内容 hash，可常年缓存） |
| 其他静态文件（`favicon.ico`、`robots.txt` 等） | `public, max-age=3600` |
| API 响应 | 完全不变：各模块自己的值，错误一律 `no-store` |

落地页响应**不带** `X-Xishu-Module`——那个头只属于 API。`www/` 不存在或没有
`index.html` 时，根路径返回与 API 相同的统一错误体（`Content-Type:
application/json; charset=utf-8`、`Cache-Control: no-store`），既不会 panic 也不会 500。

## 配置 `config.json`

```json
{
  "listen": "127.0.0.1:9094",
  "default_tz": "Asia/Shanghai",
  "modules": {"time": true, "weather": true, "quote": true, "almanac": false},
  "weather": {
    "upstream": "https://weatherapi.market.xiaomi.com/wtr-v3/weather/all",
    "app_key": "weather20151024",
    "sign": "zUFJoAR2ZVrDy1vF3D07",
    "cache_ttl_seconds": 600,
    "timeout_seconds": 10
  },
  "quote": {"daily_seed_salt": "xishu"},
  "cache_ttl_seconds": {"place": 3600},
  "ratelimit": {"per_minute": 60, "enabled": true},
  "log_level": "info"
}
```

| 字段 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `listen` | string | `127.0.0.1:9094` | 监听地址。9094 端口强制只能绑 `127.0.0.1`，其它端口可改 |
| `default_tz` | string | `Asia/Shanghai` | 默认 IANA 时区；`/v1/time` 不传 `tz` 时使用 |
| `modules.time` | bool | `true` | 关闭后 `/v1/time` 返回 501 `module_disabled` |
| `modules.weather` | bool | `true` | 同上，作用于 `/v1/weather` |
| `modules.quote` | bool | `true` | 同上，作用于 `/v1/quote`；语录文件缺失时会自动变 false |
| `modules.almanac` | bool | `false` | v1 未实现，配置为 true 也会被强制回落为 false 且始终 501 |
| `weather.upstream` | string | 小米天气 all 接口 | 天气上游完整 URL，必须是 http(s)；可指向本地桩服务便于调试 |
| `weather.app_key` | string | `weather20151024` | 上游 `appKey` 参数 |
| `weather.sign` | string | `zUFJoAR2ZVrDy1vF3D07` | 上游 `sign` 参数 |
| `weather.cache_ttl_seconds` | 整数 | `600` | 天气缓存 TTL，缓存键为 `<location_key>:<days>` |
| `weather.timeout_seconds` | 整数 | `10` | 出站请求超时（连接与整体），必须 > 0 |
| `quote.daily_seed_salt` | string | `xishu` | `daily=1` 种子盐，改它即换当日选句序列 |
| `cache_ttl_seconds.place` | 整数 | `3600` | 上游兜底解析结果写回内存索引的存活秒数（仅进程内，不落盘） |
| `ratelimit.per_minute` | 整数 | `60` | 每 IP 每分钟令牌数（桶容量即此值）；启用时须 > 0 |
| `ratelimit.enabled` | bool | `true` | 关闭后不限流（`/v1/health` 无论如何都不限流） |
| `log_level` | string | `info` | tracing env filter；也可用环境变量 `RUST_LOG` 覆盖 |

配置解析使用 `serde` + `deny_unknown_fields`：**拼错字段名会启动失败**，不会静默忽略。

## 接口清单

所有响应 `Content-Type: application/json; charset=utf-8`，并带
`X-Xishu-Module: <模块>` 与 `Cache-Control`。

统一错误体：

```json
{"error":{"code":"not_found","message":"地点没有认出来","hint":"试试南岸区 或 nanan"}}
```

`error.code` 取值：`bad_request`(400) / `not_found`(404) / `rate_limited`(429) /
`upstream_error`(502) / `module_disabled`(501) / `internal`(500)。

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| GET | `/v1/health` | 服务身份、版本、实际模块状态；不缓存、不计入限流 |
| GET | `/v1/time?tz=` | 当前时间（秒/毫秒/ISO/时区/偏移/ISO 周/年内第几天/是否周末）；`no-store` |
| GET | `/v1/weather?place=&days=&raw=` | 地名解析 + 天气；`days` 1–15 默认 5；缓存 `public, max-age=300` |
| GET | `/v1/quote?category=&count=&daily=` | 语录；`count` 1–10 默认 1；`category` 可重复或逗号分隔；`public, max-age=60`（`daily=1` 时 600） |
| GET | `/v1/almanac` | v1 留位，恒 501 `module_disabled` |
| GET | `/v1/openapi.json` | 静态 OpenAPI 3.1 |
| GET | `/api/v1/time` | 与 `/v1/time` **完全等价**（同一 handler，非 301） |
| GET | `/api/v1/weather` | 同上 |
| GET | `/api/v1/quote` | 同上 |

示例：

```bash
curl -s '127.0.0.1:9094/v1/health'
curl -s '127.0.0.1:9094/v1/time?tz=Asia/Shanghai'
curl -s '127.0.0.1:9094/v1/weather?place=nanan&days=2'
curl -s '127.0.0.1:9094/v1/weather?place=%E9%95%BF%E7%94%9F%E6%A1%A5'
curl -s '127.0.0.1:9094/v1/quote?count=2&category=%E5%8A%B1%E5%BF%97'
curl -s '127.0.0.1:9094/api/v1/quote?count=1'
```

`/v1/quote` 的返回字段与 CyQuote 完全一致（`value` / `from` / `author` / `category` /
`source`），老客户端换域名即可。`count=1` 返回对象，`count>1` 返回数组。

限流：每 IP 默认 60 次/分钟（令牌桶，按连接来源 IP，不信任 `X-Forwarded-For`），
超限 429 + `Retry-After`。`/v1/health` 不计入。

### 地名解析

`place` 支持标准名、别名、全拼、首字母，例如 `南岸区` / `南岸` / `nanan` / `na` /
`重庆南岸` / `长生桥` / `长河湾`。解析顺序：精确 → 拼音/首字母 → 前缀 → 包含 →
编辑距离 ≤2 的模糊（长度 ≥3）→ 上游搜索兜底；命中多条目时**层级更具体者优先**
（country < province < city < district < street），响应里给出 `matched_by` 与 `confidence`。
输入会做归一化（去首尾与中间空白、全角转半角、英文小写、去掉「市/区/县/镇」后缀再试）。
上游兜底命中的条目只写回**进程内存**，重启即失效，不落盘。

仅支持中国大陆：港澳台与海外地名（含拼音/英文写法）直接 404，不走上游兜底。

## 数据从哪里来

- **地名索引 `data/places.jsonc`**：由 `scripts/gen_places.py` 调用小米公开接口
  `https://weatherapi.market.xiaomi.com/wtr-v3/location/city/search` 批量抓取生成，
  每条都带真实的 `locationKey`（`weathercn:xxxx`）与经纬度，没有手抄坐标。
  当前 71 条：直辖市/省级 4、省会与首府 27、重庆 38 个区县、街道级 2。
  离线校验（不需要网络）：

  ```bash
  python3 scripts/gen_places.py --check
  # CHECK {"total": 71, "province": 4, "city": 27, "district": 38, "street": 2, "missing": 0}
  ```

  街道级 `长生桥镇`、`长河湾` 在上游没有同名气象站，`location_key` 与经纬度
  **复用南岸区站点**（`weathercn:101044000`），代表的是所在区县的天气，不是街道中心
  的微气候。抓取时的响应与选站依据留在 `tests/fixtures/xiaomi_places_search.json`。

- **天气**：小米天气 `wtr-v3/weather/all`，参数名与 key/sign 按 SPEC 原样使用；
  响应映射成自有形状（`current` / `daily` / `fetched_at` / `cached`），天气码保留上游
  字符串，文本用内置 0–30 映射表，未知码回「未知」。真实上游响应样例在
  `tests/fixtures/xiaomi_weather.json`，测试用它做 mock 上游，不访问外网。

- **语录 `data/quotes.jsonc`**：从 CyQuote 拷贝的样例结构（分类 → 语录数组），
  支持 JSONC 注释与尾逗号，空 `value` 的条目加载时会被丢弃。
  `daily=1` 用「salt + 日期 + 排序去重后的分类」做 FNV-1a 种子，同一天同分类所有人拿到同一句。

## 边界

- **不保存班级/个人数据**：课程表、值日名单、作业、记事板等私事永不上服务端；
  服务端没有数据库，不落库、不写 cookie、不区分用户，只读无状态。
- 不记录调用方自由文本：原始地名只在 `debug` 级日志出现，其余请求信息不落日志。
- 缓存与限流状态都在进程内存里，重启即清空；上游兜底地名不写盘。
- 只回答「所有人都一样」的公共事实，不做账号、收藏、个性化。
- 仅中国大陆天气；almanac（黄历）v1 未实现。

## 测试与验收

```bash
cargo test        # 单元 7 + 集成 14，全部离线
cargo build --release
```

集成测试 `tests/api.rs` 覆盖：地名解析（含 `南岸区/南岸/nanan/na/cq/山城/重庆南岸/长生桥/长河湾/zzzz`）、
层级优先、归一化（全角/空格/大小写）、认不出 404、上游兜底与内存写回、限流（连打
`per_minute+1` 次最后一次 429、health 不计入）、兼容路径一致性、天气字段映射与缓存命中、
参数校验、time/almanac/openapi 形状，以及静态落地页（`www/` 存在时 `/` 与 SPA 回落都是
`text/html` + `no-cache`、`/assets/` 常年缓存、`www/` 缺失时回 JSON 404 且 API 行为不变）。
落地页用例用 tempdir 自造 base 目录，不依赖仓库里真实的 `www/`。

冒烟（需先起服务）：

```bash
scripts/smoke.sh                       # 默认 http://127.0.0.1:9094
scripts/smoke.sh http://127.0.0.1:9095 # 指定地址
```

脚本对 SPEC 第八节的七条请求逐条断言（状态码、响应头、字段形状、地名解析结果、
兼容路径响应一致、almanac 501），打印每条结果，任一失败退出码为 1。
注意：天气两条会真实访问小米上游，需要外网；网络受限时先 `source /root/useproxy.sh`。

## 许可证

GPL-3.0-only，见 `LICENSE`。
