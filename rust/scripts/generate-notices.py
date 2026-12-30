"""Generate Windows release notices from two locked Cargo dependency graphs."""
import collections
import hashlib
import json
import pathlib
import re
import subprocess

ROOT = pathlib.Path(__file__).resolve().parents[2]
RUST = ROOT / "rust"
DOC = ROOT / "doc/rust-rewrite"
TARGET = "x86_64-pc-windows-msvc"
ROOTS = [("Cargo.toml", "netclip-app"), ("gpui-spike/Cargo.toml", "netclip-settings")]


def cargo(manifest, *args):
    return subprocess.check_output(
        ["cargo", *args, "--manifest-path", str(RUST / manifest), "--locked"],
        cwd=RUST, text=True, encoding="utf-8"
    )


def graph():
    normal, build = {}, {}
    memberships = collections.defaultdict(set)
    for manifest, binary in ROOTS:
        metadata = json.loads(cargo(manifest, "metadata", "--format-version", "1",
                                    "--filter-platform", TARGET))
        lookup = collections.defaultdict(list)
        for package in metadata["packages"]:
            lookup[(package["name"], package["version"])].append(package)
        for edges, result in [("normal", normal), ("normal,build", build)]:
            tree = cargo(manifest, "tree", "-p", binary, "--target", TARGET, "-e", edges,
                         "--prefix", "none", "--format", "{p}")
            for line in tree.splitlines():
                match = re.match(r"^(\S+) v(\S+)", line)
                if not match:
                    if line.strip():
                        raise RuntimeError("Unrecognized cargo tree line: " + line)
                    continue
                candidates = lookup[match.groups()]
                if len(candidates) != 1:
                    raise RuntimeError("Ambiguous package: " + repr(match.groups()))
                package = candidates[0]
                result[package["id"]] = package
                if edges == "normal":
                    memberships[package["id"]].add(binary)
    return normal, build, memberships


def read_text(path):
    data = path.read_text(encoding="utf-8-sig").replace("\r\n", "\n").replace("\r", "\n")
    if not data.strip() or "\x00" in data:
        raise RuntimeError("Invalid notice: " + str(path))
    return data.rstrip() + "\n"


def package_texts(package):
    directory = pathlib.Path(package["manifest_path"]).parent
    supplement = RUST / "third-party-notice-supplements" / (
        package["name"] + "-" + package["version"])
    found = {}
    pattern = re.compile(r"^(licen[cs]e|copying|notice|copyright|unlicense|authors)([._-]|$)", re.I)
    for path in sorted(directory.iterdir()):
        if path.is_file() and pattern.match(path.name):
            found[path.name] = (read_text(path), "crate archive: " + path.name)
    for subdir in ["LICENSES", "licenses", "LICENSE", "licenses-text"]:
        folder = directory / subdir
        if folder.is_dir():
            for path in sorted(folder.rglob("*")):
                if path.is_file():
                    name = path.relative_to(directory).as_posix()
                    found[name] = (read_text(path), "crate archive: " + name)
    declared = package.get("license_file")
    if declared:
        path = pathlib.Path(declared)
        if not path.is_absolute():
            path = directory / path
        name = "declared license file"
        found[name] = (read_text(path), "crate archive: " + name)
    if supplement.is_dir():
        records = json.loads((supplement / "sources.json").read_text(encoding="utf-8-sig"))
        for record in records:
            name = record["file"]
            found["upstream/" + name] = (read_text(supplement / name), record["url"])
    if not any(re.search(r"licen[cs]e|copying|unlicense|/MIT\.txt|/LICENSE", name, re.I)
               for name in found):
        raise RuntimeError("Missing license text for " + package["name"] + " " + package["version"])
    return found


def generate():
    normal, build, memberships = graph()
    bodies = {}
    entries = []

    def add_body(content, source):
        digest = hashlib.sha256(content.encode("utf-8")).hexdigest()
        bodies.setdefault(digest, content)
        return (digest, source)

    for package in sorted(normal.values(), key=lambda p: (p["name"], p["version"])):
        if not package["source"]:
            continue
        if not package["source"].startswith("registry+"):
            raise RuntimeError("Unreviewed source: " + package["source"])
        texts = package_texts(package)
        refs = [add_body(content, source) for content, source in texts.values()]
        entries.append((package["name"], package["version"], package.get("license") or "See text",
                        ", ".join(package.get("authors", [])), package.get("repository") or "",
                        ", ".join(sorted(memberships[package["id"]])), refs))
    lucide = RUST / "gpui-spike/assets/lucide/LICENSE"
    entries.append(("Lucide icons", "0.468.0", "ISC; portions MIT", "",
                    "https://github.com/lucide-icons/lucide/tree/0.468.0", "netclip-settings",
                    [add_body(read_text(lucide), "Repository: rust/gpui-spike/assets/lucide/LICENSE")]))
    lines = [
        "# 第三方许可与版权声明", "",
        "适用于 Windows x86-64 便携版。项目自身的许可见随附 LICENSE。", "",
        "本清单从两个发布程序的锁定 Cargo 默认特性依赖图生成，包含正常依赖和过程宏。"
        "这是保守的编译依赖清单，不能证明每个包的代码均被链接。纯构建工具不在清单内。"
        "依赖审计方法见源码中的 LICENSE_AUDIT.md。", "",
        "相同正文合并展示。多许可项目保留所提供的许可文本，具体适用范围以各声明为准。", "",
        "## 组件索引", ""
    ]
    for name, version, license_id, authors, repo, bins, refs in entries:
        lines += ["### " + name + " " + version, "",
                  "- 许可声明：" + license_id,
                  "- 程序：" + bins]
        if name != "Lucide icons":
            lines += ["- 发布包：https://crates.io/crates/" + name + "/" + version]
        if repo:
            lines += ["- 上游：" + repo]
        if authors:
            lines += ["- 包内作者字段：" + authors]
        for digest, source in refs:
            lines += ["- [" + digest[:12] + "](#notice-" + digest + ") · " + source]
        lines += [""]
    lines += ["## 许可及附带声明正文", ""]
    fence = chr(96) * 4
    for digest, content in sorted(bodies.items()):
        lines += ['<a id="notice-' + digest + '"></a>', "### " + digest[:12], "",
                  fence + "text", content.rstrip("\n"), fence, ""]
    output = "\n".join(lines)
    (DOC / "THIRD_PARTY_NOTICES.md").write_text(output, encoding="utf-8", newline="\n")
    only_build = sorted((p["name"], p["version"]) for k, p in build.items() if k not in normal)
    audit = [
        "# Windows 发布许可审计", "",
        "运行 python 3.10+ 和 Cargo，在仓库执行 powershell -File rust/scripts/license-list.ps1。",
        "需要已缓存的依赖或可访问 Cargo registry。生成器使用 --locked，不编译程序。", "",
        "目标为 x86_64-pc-windows-msvc。分别从 netclip-app 和 netclip-settings 使用默认特性运行 "
        "cargo tree -e normal 与 -e normal,build。按包身份去重，包含本地包的数量分别为 "
        + str(len(normal)) + " 和 " + str(len(build)) + "。", "",
        "发布清单包含 normal 图中的 registry 包及仓库内 Lucide 图标。过程宏可能只在编译期执行，"
        "因此该图仍为保守清单。build 专属依赖是编译辅助工具，不自动视为随程序分发。"
        "gpui-pre 的 Windows 资源及 gpui-pre-windows 的着色器源属于已列出的相应组件。", "",
        "仅 build 图新增的包如下。", ""
    ]
    audit += ["- " + name + " " + version for name, version in only_build]
    audit += ["", "缺少包内许可时，使用 third-party-notice-supplements 中对应版本的上游提交许可，"
              "来源记录在 sources.json。seahash 使用旧许可档案中的 Debian 上游版权及 MIT 正文。"
              "原始许可与 NOTICE 仍按组件保留索引。", ""]
    (DOC / "LICENSE_AUDIT.md").write_text("\n".join(audit), encoding="utf-8", newline="\n")
    print("Generated", len(entries), "components,", len(bodies), "unique texts.")


if __name__ == "__main__":
    generate()

