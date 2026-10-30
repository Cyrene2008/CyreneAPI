#!/usr/bin/env python3
"""按 SPEC §5 从小米公开 city/search 生成地名索引；只用 Python 标准库。"""

import argparse
import concurrent.futures
import datetime
import json
import math
import pathlib
import threading
import time
import urllib.error
import urllib.parse
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parents[1]
SEARCH_URL = "https://weatherapi.market.xiaomi.com/wtr-v3/location/city/search"
PARAMS = {
    "appKey": "weather20151024",
    "sign": "zUFJoAR2ZVrDy1vF3D07",
    "locale": "zh_cn",
}
# 只维护名字/读音；location_key 和经纬度必须来自实际上游响应，不能手抄。
MUNICIPALITIES = [
    ("北京市", "beijing", "bj"),
    ("上海市", "shanghai", "sh"),
    ("天津市", "tianjin", "tj"),
    ("重庆市", "chongqing", "cq"),
]
# 按用户补充范围：仅中国大陆省会/自治区首府；港澳台和海外不抓取、不兜底。
CAPITALS = [
    ("河北省", "hebei", "hb", "石家庄市", "shijiazhuang", "sjz"),
    ("山西省", "shanxi", "sx", "太原市", "taiyuan", "ty"),
    ("辽宁省", "liaoning", "ln", "沈阳市", "shenyang", "sy"),
    ("吉林省", "jilin", "jl", "长春市", "changchun", "cc"),
    ("黑龙江省", "heilongjiang", "hlj", "哈尔滨市", "haerbin", "heb"),
    ("江苏省", "jiangsu", "js", "南京市", "nanjing", "nj"),
    ("浙江省", "zhejiang", "zj", "杭州市", "hangzhou", "hz"),
    ("安徽省", "anhui", "ah", "合肥市", "hefei", "hf"),
    ("福建省", "fujian", "fj", "福州市", "fuzhou", "fz"),
    ("江西省", "jiangxi", "jx", "南昌市", "nanchang", "nc"),
    ("山东省", "shandong", "sd", "济南市", "jinan", "jn"),
    ("河南省", "henan", "hn", "郑州市", "zhengzhou", "zz"),
    ("湖北省", "hubei", "hb", "武汉市", "wuhan", "wh"),
    ("湖南省", "hunan", "hn", "长沙市", "changsha", "cs"),
    ("广东省", "guangdong", "gd", "广州市", "guangzhou", "gz"),
    ("海南省", "hainan", "hn", "海口市", "haikou", "hk"),
    ("四川省", "sichuan", "sc", "成都市", "chengdu", "cd"),
    ("贵州省", "guizhou", "gz", "贵阳市", "guiyang", "gy"),
    ("云南省", "yunnan", "yn", "昆明市", "kunming", "km"),
    ("陕西省", "shaanxi", "sx", "西安市", "xian", "xa"),
    ("甘肃省", "gansu", "gs", "兰州市", "lanzhou", "lz"),
    ("青海省", "qinghai", "qh", "西宁市", "xining", "xn"),
    ("内蒙古自治区", "neimenggu", "nmg", "呼和浩特市", "huhehaote", "hhht"),
    ("广西壮族自治区", "guangxi", "gx", "南宁市", "nanning", "nn"),
    ("西藏自治区", "xizang", "xz", "拉萨市", "lasa", "ls"),
    ("宁夏回族自治区", "ningxia", "nx", "银川市", "yinchuan", "yc"),
    ("新疆维吾尔自治区", "xinjiang", "xj", "乌鲁木齐市", "wulumuqi", "wlmq"),
]
# name, 简称, 无声调拼音, 首字母；自治县的上游常用短名亦列作别名。
DISTRICTS = [
    ("万州区", "万州", "wanzhou", "wz"),
    ("涪陵区", "涪陵", "fuling", "fl"),
    ("渝中区", "渝中", "yuzhong", "yz"),
    ("大渡口区", "大渡口", "dadukou", "ddk"),
    ("江北区", "江北", "jiangbei", "jb"),
    ("沙坪坝区", "沙坪坝", "shapingba", "spb"),
    ("九龙坡区", "九龙坡", "jiulongpo", "jlp"),
    ("南岸区", "南岸", "nanan", "na"),
    ("北碚区", "北碚", "beibei", "bb"),
    ("綦江区", "綦江", "qijiang", "qj"),
    ("大足区", "大足", "dazu", "dz"),
    ("渝北区", "渝北", "yubei", "yb"),
    ("巴南区", "巴南", "banan", "bn"),
    ("黔江区", "黔江", "qianjiang", "qj"),
    ("长寿区", "长寿", "changshou", "cs"),
    ("江津区", "江津", "jiangjin", "jj"),
    ("合川区", "合川", "hechuan", "hc"),
    ("永川区", "永川", "yongchuan", "yc"),
    ("南川区", "南川", "nanchuan", "nc"),
    ("璧山区", "璧山", "bishan", "bs"),
    ("铜梁区", "铜梁", "tongliang", "tl"),
    ("潼南区", "潼南", "tongnan", "tn"),
    ("荣昌区", "荣昌", "rongchang", "rc"),
    ("开州区", "开州", "kaizhou", "kz"),
    ("梁平区", "梁平", "liangping", "lp"),
    ("武隆区", "武隆", "wulong", "wl"),
    ("城口县", "城口", "chengkou", "ck"),
    ("丰都县", "丰都", "fengdu", "fd"),
    ("垫江县", "垫江", "dianjiang", "dj"),
    ("忠县", "忠", "zhong", "z"),
    ("云阳县", "云阳", "yunyang", "yy"),
    ("奉节县", "奉节", "fengjie", "fj"),
    ("巫山县", "巫山", "wushan", "ws"),
    ("巫溪县", "巫溪", "wuxi", "wx"),
    ("石柱土家族自治县", "石柱", "shizhu", "sz"),
    ("秀山土家族苗族自治县", "秀山", "xiushan", "xs"),
    ("酉阳土家族苗族自治县", "酉阳", "youyang", "yy"),
    ("彭水苗族土家族自治县", "彭水", "pengshui", "ps"),
]
STREETS = [
    ("长生桥镇", "长生桥", "changshengqiao", "csq"),
    ("长河湾", "长河湾", "changhewan", "chw"),
]


def unique(values):
    return list(dict.fromkeys(values))


def short_parent(name):
    for suffix in ("壮族自治区", "回族自治区", "维吾尔自治区", "自治区", "省", "市"):
        if name.endswith(suffix):
            return name[:-len(suffix)]
    return name


def spec(name, short, pinyin, initials, level, parent, parent_py="", parent_initials=""):
    suffix_py = {"province": "shi", "city": "shi", "district": "qu", "street": "zhen"}[level]
    suffix_initial = {"province": "s", "city": "s", "district": "q", "street": "z"}[level]
    if name.endswith("县"):
        suffix_py, suffix_initial = "xian", "x"
    if level == "street" and not name.endswith("镇"):
        suffix_py, suffix_initial = "", ""
    aliases = [name, short, short_parent(parent) + short, parent + name]
    if level == "district" and name.endswith("自治县"):
        aliases.append(short + "县")
    result = {
        "standard_name": name if level == "province" else parent + " " + name,
        "aliases": unique(aliases),
        "pinyin": unique([pinyin, pinyin + suffix_py, parent_py + pinyin]),
        "initials": unique([initials, initials + suffix_initial, parent_initials + initials]),
        "level": level,
        "parent": parent,
    }
    if name == "重庆市":
        result["aliases"] += ["渝", "山城"]
    return result


def build_specs():
    specs = [spec(n, n[:-1], p, i, "province", "中国") for n, p, i in MUNICIPALITIES]
    specs += [spec(n, n[:-1], p, i, "city", parent, pp, pi)
              for parent, pp, pi, n, p, i in CAPITALS]
    specs += [spec(n, short, p, i, "district", "重庆市", "chongqing", "cq")
              for n, short, p, i in DISTRICTS]
    for n, short, p, i in STREETS:
        item = spec(n, short, p, i, "street", "重庆市 南岸区", "chongqingnanan", "cqna")
        item["aliases"] = unique(item["aliases"] + ["南岸" + short, "重庆" + short,
                                                   "重庆南岸" + short, "重庆市南岸区" + short])
        specs.append(item)
    return specs


class Fetcher:
    def __init__(self, timeout):
        self.timeout = timeout
        self.records = []
        self.lock = threading.Lock()

    def search(self, name):
        url = SEARCH_URL + "?" + urllib.parse.urlencode({"name": name, **PARAMS})
        last_error = None
        for attempt in range(3):
            try:
                request = urllib.request.Request(url, headers={"User-Agent": "CyreneAPI/0.1.0"})
                with urllib.request.urlopen(request, timeout=self.timeout) as response:
                    data = json.load(response)
                    status = response.status
                if not isinstance(data, list):
                    raise ValueError("city/search 未返回数组")
                with self.lock:
                    self.records.append({"query": name, "url": url, "http_status": status, "response": data})
                return data
            except (urllib.error.URLError, TimeoutError, OSError, ValueError) as error:
                last_error = error
                if attempt < 2:
                    time.sleep(attempt + 1)
        raise RuntimeError(f"查询 {name!r} 失败：{last_error}")


def valid_record(record, item):
    name = record.get("name", "")
    if name not in item["aliases"]:
        return False
    # 同名区县不得串省；所有非大陆结果均拒绝，不能用 accu 站点作兜底。
    affiliation = record.get("affiliation", "")
    if "中国" not in affiliation or any(region in affiliation for region in ("台湾", "香港", "澳门", "台灣", "臺灣")):
        return False
    if item["level"] != "province":
        parents = [short_parent(part) for part in item["parent"].split()]
        if not all(parent in affiliation for parent in parents):
            return False
    return str(record.get("locationKey", "")).startswith("weathercn:")


def fill(item, record):
    entry = dict(item)
    entry["location_key"] = record["locationKey"]
    entry["latitude"] = float(record["latitude"])
    entry["longitude"] = float(record["longitude"])
    entry["aliases"] = unique(entry["aliases"] + [record["name"]])
    return entry


def fetch_entry(item, fetcher):
    local_name = item["standard_name"].split(" ")[-1]
    queries = unique([local_name, item["aliases"][1], item["standard_name"], *item["aliases"]])
    for query in queries:
        for record in fetcher.search(query):
            if valid_record(record, item):
                entry = fill(item, record)
                print(f"OK {entry['standard_name']} -> {entry['location_key']} "
                      f"({entry['latitude']}, {entry['longitude']})", flush=True)
                return entry, {"standard_name": item["standard_name"], "query": query, "record": record}
    if item["level"] == "street":
        return None, {"standard_name": item["standard_name"], "fallback": "南岸区气象站"}
    print(f"WARN 跳过：未找到同名同上级大陆天气站：{item['standard_name']}", flush=True)
    return None, {"standard_name": item["standard_name"], "skipped": "无同名同上级大陆天气站"}


def validate(entries, strict=False):
    expected = build_specs()
    by_name = {e["standard_name"]: e for e in entries}
    assert len(by_name) == len(entries), "标准名重复"
    expected_names = {e["standard_name"] for e in expected}
    assert set(by_name) <= expected_names, "多出非要求的地名条目"
    missing = sorted(expected_names - set(by_name))
    if missing:
        print("WARN 本次索引缺少：" + "、".join(missing), flush=True)
    if strict:
        assert not missing, "首批中国大陆地名覆盖不全"
    for entry in entries:
        assert entry["aliases"] and entry["pinyin"] and entry["initials"]
        key = entry["location_key"]
        assert key.startswith("weathercn:") and key[len("weathercn:"):].isdigit(), key
        assert math.isfinite(entry["latitude"]) and -90 <= entry["latitude"] <= 90
        assert math.isfinite(entry["longitude"]) and -180 <= entry["longitude"] <= 180
    if "重庆市" in by_name:
        assert "cq" in by_name["重庆市"]["initials"]
        assert {"渝", "山城"} <= set(by_name["重庆市"]["aliases"])
    if "重庆市 南岸区" in by_name:
        assert "nanan" in by_name["重庆市 南岸区"]["pinyin"]
        assert "na" in by_name["重庆市 南岸区"]["initials"]
    counts = {level: sum(e["level"] == level for e in entries)
              for level in ("province", "city", "district", "street")}
    if strict:
        assert counts["province"] == len(MUNICIPALITIES)
        assert counts["city"] == len(CAPITALS)
        assert counts["district"] == len(DISTRICTS) == 38
        assert counts["street"] == len(STREETS) == 2
    print("CHECK " + json.dumps({"total": len(entries), **counts, "missing": len(missing)}, ensure_ascii=False), flush=True)
    return counts


def atomic_write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_name(path.name + ".tmp")
    temporary.write_text(text, encoding="utf-8")
    temporary.replace(path)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=pathlib.Path, default=ROOT / "data/places.jsonc")
    parser.add_argument("--report", type=pathlib.Path, default=ROOT / "tests/fixtures/xiaomi_places_search.json")
    parser.add_argument("--workers", type=int, default=4)
    parser.add_argument("--timeout", type=float, default=20)
    parser.add_argument("--check", action="store_true", help="仅离线验证生成文件的条数与覆盖")
    args = parser.parse_args()
    if args.check:
        text = args.output.read_text(encoding="utf-8")
        validate(json.loads("\n".join(line for line in text.splitlines() if not line.lstrip().startswith("//"))), strict=True)
        return
    if args.workers < 1 or args.timeout <= 0:
        parser.error("workers 和 timeout 必须大于 0")
    items = build_specs()
    print("SKIP 中国大陆以外地名（港澳台/海外），不请求、不兜底", flush=True)
    previous = {}
    if args.output.exists():
        old_text = args.output.read_text(encoding="utf-8")
        try:
            old_entries = json.loads("\n".join(line for line in old_text.splitlines() if not line.lstrip().startswith("//")))
            allowed = {item["standard_name"] for item in items}
            previous = {entry["standard_name"]: entry for entry in old_entries if entry["standard_name"] in allowed}
        except (ValueError, KeyError, TypeError):
            print("WARN 旧索引格式不合法，不能作为网络失败时的保留副本", flush=True)
    fetcher = Fetcher(args.timeout)
    results = []
    errors = []
    with concurrent.futures.ThreadPoolExecutor(max_workers=args.workers) as pool:
        futures = [pool.submit(fetch_entry, item, fetcher) for item in items]
        for item, future in zip(items, futures):
            try:
                results.append((item, *future.result()))
            except Exception as error:
                message = str(error)
                errors.append(message)
                print("WARN " + message + "；保留已成功条目并继续", flush=True)
                results.append((item, None, {"standard_name": item["standard_name"], "skipped": message}))
    # 即使部分请求失败，也保存真实查询记录便于定位；绝不合成上游响应。
    report = {
        "fetched_at": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "endpoint": SEARCH_URL,
        "fetches": sorted(fetcher.records, key=lambda r: r["query"]),
        "selections": [selection for _, _, selection in results],
        "errors": errors,
    }
    atomic_write(args.report, json.dumps(report, ensure_ascii=False, indent=2) + "\n")
    successful = {entry["standard_name"]: entry for _, entry, _ in results if entry}
    nanan = successful.get("重庆市 南岸区", previous.get("重庆市 南岸区"))
    entries = []
    for item, entry, _ in results:
        if entry is None and item["standard_name"] in previous:
            entry = previous[item["standard_name"]]
            print("KEEP 旧索引已成功条目：" + item["standard_name"], flush=True)
        if entry is None and item["level"] == "street" and nanan is not None:
            # 只允许这两条大陆 street 样例复用直接上级站点；无父站时跳过，绝不编造。
            entry = dict(item)
            entry.update({key: nanan[key] for key in ("location_key", "latitude", "longitude")})
            print(f"PARENT-STATION {item['standard_name']} -> {entry['location_key']} "
                  "（上游无同名街道站，复用南岸区真实气象站与站点坐标）", flush=True)
        if entry is not None:
            entries.append(entry)
    validate(entries)
    comment = ("// 由 scripts/gen_places.py 真实抓取小米公开 city/search 自动生成。\n"
               "// 长生桥镇/长河湾无同名上游站：location_key/经纬度均复用南岸区气象站，非街道中心坐标。\n"
               "// 查询响应与选站依据见 tests/fixtures/xiaomi_places_search.json。\n")
    atomic_write(args.output, comment + json.dumps(entries, ensure_ascii=False, indent=2) + "\n")
    print(f"WROTE {args.output}; provenance={args.report}", flush=True)


if __name__ == "__main__":
    main()
