"""Build the optional Streetkid ride shortcut from the user's own Cyberpunk 2077 PC 2.51 files.

Run with --game GAME_DIRECTORY to verify the branch in memory. Pass --output FILE.archive
to save a private local override. Never redistribute the generated archive. This tool writes
no game scripts or saves and does not choose any dialogue options.
"""
import argparse
import hashlib
from pathlib import Path
import struct
import sys
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "patchday"))
import cr2w_read
import sector25

FACT = "cvr_skip_padre_ride"
SCENE = r"base\quest\main_quests\prologue\q000\scenes\q000_kid_01c_car.scene"
RIDE = 3611354045024422128
PARENT = 3253250846698235392
HEADER = struct.Struct("<4sIQIQIQ")
ENTRY = struct.Struct("<QQIIIII20s")
SEGMENT = struct.Struct("<QII")
CHUNK = struct.Struct("<HHIIIII")
u32 = struct.Struct("<I").pack
u16 = struct.Struct("<H").pack

# Pin the relevant local build. Only load the known game codec after checking it.
CODEC_SHA256 = "1567c959a19e6fd3a21c147ade9f5764e8cf6a2c9f27f30abe375b07505a7788"
INDEX_SHA256 = "637f2d41e1b1997cd124b3e301f4b87d870435bbc04e357d457170449f55f9fb"
SEGMENT_SHA256 = {
    RIDE: "697dc34709738e14c662cb07d1d43ca0d2cef8169ccc07519f073b48dd9ed8b0",
    PARENT: "ff777b40abae65de4ae4da24e00b32bf0b36c94d889db890e705460cb8e0277e",
}
MOD_SHA256 = "8dfd93af589f8ceba3194726e12012dab2eac77e34a1d09f2dbb688f22337bd3"


def require(test, message):
    if not test:
        raise ValueError(message)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def source(game):
    def local(relative):
        path = (game / relative).resolve(strict=True)
        require(path.is_file() and path.is_relative_to(game), f"Invalid installation file: {relative}")
        return path

    local("bin/x64/Cyberpunk2077.exe")
    codec = local("bin/x64/oo2ext_7_win64.dll")
    require(digest(codec.read_bytes()) == CODEC_SHA256, "Unsupported game codec")
    sector25.GAME = game
    base = local("archive/pc/content/basegame_4_gamedata.archive")
    with base.open("rb") as fp:
        magic, ver, pos, size, _, _, length = HEADER.unpack(fp.read(HEADER.size))
        require(magic == b"RDAR" and ver == 12 and pos + size <= length == base.stat().st_size
                and size < 100_000_000, "Unexpected archive header")
        fp.seek(pos)
        table = fp.read(size)
        require(digest(table) == INDEX_SHA256, "Expected the supported PC 2.51 game data archive")
        n, m, d = struct.unpack_from("<III", table, 16)
        segments = 28 + n * ENTRY.size
        deps = segments + m * SEGMENT.size
        require(deps + 8 * d == len(table), "Invalid index")
        files = {}
        for i in range(n):
            key, time, inline, s0, s1, d0, d1, sha = ENTRY.unpack_from(table, 28 + i * ENTRY.size)
            if key not in SEGMENT_SHA256:
                continue
            require(inline == 0 and s0 + 1 == s1 <= m and d0 <= d1 <= d, "Unknown resource layout")
            off, stored, raw_size = SEGMENT.unpack_from(table, segments + SEGMENT.size * s0)
            require(off + stored <= pos and stored <= raw_size < 1_048_576, "Invalid segment")
            fp.seek(off)
            packed = fp.read(stored)
            require(digest(packed) == SEGMENT_SHA256[key], "Modified game resource")
            data = sector25.kraken(packed)
            require(len(data) == raw_size and hashlib.sha1(data).digest() == sha, "Resource mismatch")
            files[key] = (data, time, table[deps + 8 * d0:deps + 8 * d1])
    require(files.keys() == SEGMENT_SHA256.keys() and sector25.fnv1a64(SCENE) == RIDE, "Wrong resources")
    return files


def flat(value):
    if isinstance(value, list):
        return [flat(x) for x in value]
    if isinstance(value, dict):
        if "$struct" in value:
            return {k: flat(v) for k, _, v in value["props"]}
        if "$chunk" in value:
            return value["$chunk"]
        return {k: flat(v) for k, v in value.items()}
    return value


def props(c, i):
    return {key: flat(value) for key, _, value in c.chunk(i)["props"]}


def nodes(c):
    ids = props(c, 1)["graph"]
    graph = {props(c, i)["nodeId"]["id"]: i for i in ids}
    require(len(graph) == len(ids), "Duplicate scene node ID")
    return graph


def targets(c, graph, node):
    sockets = props(c, graph[node])["outputSockets"]
    return [[(q["nodeId"]["id"], q["isockStamp"]["name"], q["isockStamp"]["ordinal"])
             for q in s.get("destinations", [])] for s in sockets]


def inspect(graph, quest):
    c = cr2w_read.Cr2w(graph)
    q = cr2w_read.Cr2w(quest)
    nd = nodes(c)
    require(len(nd) == 269 and len(c.chunks) == 2126 and not c.buffers, "Expected 2.51 scene data")
    require(props(c, 0)["version"] == 5 and SCENE in q.imports, "Unexpected version or parent")
    require(targets(c, nd, 801)[0] == [(875, 0, 1), (1863, 0, 1)]
            and props(c, nd[801])["options"][0]["caption"] == "get in", "Unknown boarding action")
    require(targets(c, nd, 362)[0] == [(1325, 0, 0), (1332, 0, 1)]
            and targets(c, nd, 1332)[0] == [(88, 0, 1)], "Unexpected checkpoint route")
    require(props(c, 1467)["entityReference"]["reference"] == "#q000_kid_spwn_jump_down", "Unknown marker")
    require(props(c, 267)["realPath"].endswith("/10_go_inside_elevator"), "Unknown objective")
    require(props(q, 551)["sceneFile"]["$ref"] == SCENE and not props(q, 567).get("connections"),
            "Unknown parent exit wiring")
    require(props(c, 1986)["factName"] == "q000_kid_01c_ft", "Unexpected exit condition")
    return c, nd


def raw(c, i):
    _, _, _, size, pos, _, _ = c.chunks[i]
    return c.d[pos:pos + size]


def field(c, name, typ, value):
    return struct.pack("<HHI", c.names.index(name), c.names.index(typ), 4 + len(value)) + value


def obj(*fields):
    return b"\0" + b"".join(fields) + b"\0\0"


def edit(c, data, **changes):
    """Change named fields only. Preserve any other serialized fields byte for byte."""
    require(data[0] == 0, "Native serialization not supported")
    out = bytearray(b"\0")
    pos = 1
    while pos < len(data) - 2:
        name, typ, size = struct.unpack_from("<HHI", data, pos)
        end = pos + 4 + size
        require(size >= 4 and end <= len(data) - 2, "Unexpected field")
        key = c.names[name]
        if key in changes:
            out += field(c, key, c.names[typ], changes.pop(key))
        else:
            out += data[pos:end]
        pos = end
    require(data[pos:] == b"\0\0" and not changes, "Missing fields")
    return bytes(out) + b"\0\0"


def array(items):
    return u32(len(items)) + b"".join(items)


def socket_bytes(c, links):
    def stamp(name, ordinal):
        return obj(field(c, "name", "Uint16", u16(name)), field(c, "ordinal", "Uint16", u16(ordinal)))

    def dest(item):
        return obj(field(c, "nodeId", "scnNodeId", obj(field(c, "id", "Uint32", u32(item["nodeId"]["id"])))),
                   field(c, "isockStamp", "scnInputSocketStamp", stamp(**item["isockStamp"])))

    parts = []
    for s in links:
        attrs = [field(c, "stamp", "scnOutputSocketStamp", stamp(**s["stamp"]))]
        if s.get("destinations"):
            encoded = array([dest(v) for v in s["destinations"]])
            attrs.append(field(c, "destinations", "array:scnInputSocketId", encoded))
        parts.append(obj(*attrs))
    return array(parts)


def outputs(*groups):
    return [dict(stamp=dict(name=0, ordinal=i),
                 destinations=[dict(nodeId=dict(id=k), isockStamp=dict(name=0, ordinal=o)) for k, o in dests])
            for i, dests in enumerate(groups)]


def fact():
    name = FACT.encode("ascii")
    require(len(name) < 64, "Short string expected")
    return bytes([len(name) | 128]) + name


# New ID, local template ID, ordered groups of (destination, input ordinal).
# 801 is the player's own boarding confirmation. The false branch keeps both native outputs.
# Skip before applying the driving restrictions. Retire the idle sequence and the previous
# quest phase, advance objectives 07–09, unlock the contact and reuse checkpoint 362's exits.
# Never set q000_kid_01c_ft. That exit is unconnected in this parent quest.
PLAN = [
    (4101, 1880, [[(4102, 1)], [(875, 1), (1863, 1)]]),
    (4102, 1063, [[(1865, 0), (991, 1), (4103, 3)]]),
    (4103, 15, [[(4104, 1)]]),
    (4104, 234, [[(4105, 3)]]),
    (4105, 80, [[(4106, 1)]]),
    (4106, 79, [[(4107, 3)]]),
    (4107, 86, [[(843, 1), (4108, 1)]]),
    (4108, 980, [[(4109, 1)]]),
    (4109, 993, [[(1325, 0), (1332, 1)]]),
]


def adapter(c, nd):
    chunks = [(i, raw(c, i)) for i in range(len(c.chunks))]

    def add(template, **changes):
        data = raw(c, template)
        if changes:
            data = edit(c, data, **changes)
        chunks.append((template, data))
        return len(chunks) - 1

    def handle(i):
        return u32(i + 1)

    graph = props(c, 1)["graph"]
    for k, template, links in PLAN:
        require(k not in nd and k < 65536, "ID conflict")
        src = nd[template]
        q = props(c, src)["questNode"]
        info = props(c, q)
        require(info["id"] == template, "Source node differs")
        sockets = info["sockets"]
        require(all(not props(c, s).get("connections") for s in sockets), "Linked sockets")
        edits = dict(sockets=array([handle(add(s)) for s in sockets]), id=u16(k))
        if k == 4101:
            comp = add(583, factName=fact())
            cond = add(info["condition"], type=handle(comp))
            edits["condition"] = handle(cond)
        else:
            typ = info["type"]
            if k == 4102:
                require(props(c, typ)["value"] == 0 and props(c, typ)["setExactValue"], "Expected reset")
                clone = add(typ, factName=fact())
            elif "path" in props(c, typ):
                clone = add(typ, path=handle(add(props(c, typ)["path"])))
            else:
                clone = add(typ)
            edits["type"] = handle(clone)
        new_q = add(q, **edits)
        graph.append(add(src, nodeId=obj(field(c, "id", "Uint32", u32(k))),
                         outputSockets=socket_bytes(c, outputs(*links)), questNode=handle(new_q)))

    src = nd[801]
    sockets = props(c, src)["outputSockets"]
    require(edit(c, raw(c, src), outputSockets=socket_bytes(c, sockets)) == raw(c, src),
            "Unknown socket serialization")
    sockets[0] = outputs([(4101, 1)])[0]
    chunks[src] = (src, edit(c, raw(c, src), outputSockets=socket_bytes(c, sockets)))
    chunks[1] = (1, edit(c, raw(c, 1), graph=array([handle(i) for i in graph])))
    return chunks


def encode(c, chunks):
    table_at = c.tables[4][0]
    body_at = table_at + CHUNK.size * len(chunks)
    require(not any(any(row) for row in c.tables[5:]), "Unsupported buffer tables")
    buf = bytearray(c.d[:table_at])
    toc, body = bytearray(), bytearray()
    for i, data in chunks:
        name, flags, parent, _, _, template, crc = c.chunks[i]
        require(not (flags or parent or template or crc), "Unsupported chunk header")
        toc += CHUNK.pack(name, flags, parent, len(data), body_at + len(body), template, crc)
        body += data
    struct.pack_into("<III", buf, 40 + 12 * 4, table_at, len(chunks), zlib.crc32(toc))
    size = body_at + len(body)
    struct.pack_into("<III", buf, 24, size, size, 0xDEADBEEF)
    struct.pack_into("<I", buf, 32, zlib.crc32(buf[:160]))
    return bytes(buf + toc + body)


def verify(c, nd, data):
    new = cr2w_read.Cr2w(data)
    ids = nodes(new)
    require(ids == {**nd, **{k: ids[k] for k, _, _ in PLAN}}, "Invalid graph")
    require(all(raw(c, i) == raw(new, i) for i in range(len(c.chunks)) if i not in (1, nd[801])),
            "Unexpected original node edit")
    require(targets(new, ids, 801)[0] == [(4101, 0, 1)]
            and targets(new, ids, 801)[1:] == targets(c, nd, 801)[1:], "Wrong option affected")
    for k, src, links in PLAN:
        d = props(new, ids[k])
        q = props(new, d["questNode"])
        require(q["id"] == k and d["isockMappings"] == props(c, nd[src])["isockMappings"], "Input mismatch")
        require(targets(new, ids, k) == [[(n, 0, o) for n, o in group] for group in links],
                "Branch wiring mismatch")
        for group in links:
            for n, ordinal in group:
                inputs = props(new, ids[n]).get("isockMappings")
                if inputs:
                    require(inputs[ordinal] in ("Active", "Succeeded", "In"), "Undesired input")
                else:
                    require(ordinal == 0, "Invalid input")
        if k == 4101:
            require(d["osockMappings"] == ["True", "False"], "Unsupported branch")
            cond = props(new, props(new, q["condition"])["type"])
            require(cond == dict(factName=FACT, value=1, comparisonType="GreaterOrEqual"), "Wrong condition")
        elif k == 4102:
            require(props(new, q["type"]) == dict(factName=FACT, value=0, setExactValue=True), "Missing reset")
        elif k < 4108:
            path = props(new, props(new, q["type"])["path"])["realPath"]
            require(path.rsplit("/", 1)[-1][:2] == ("07", "08", "08", "09", "09")[k - 4103], "Wrong objective")
        else:
            require(props(new, q["type"])["factName"] == ("q000_padre_char_entry", "padre_met")[k - 4108],
                    "Wrong contact fact")
    require(targets(new, ids, 4101)[1] == targets(c, nd, 801)[0], "Default path changed")
    require(targets(new, ids, 4109) == targets(c, nd, 362), "Destination mismatch")
    require(encode(new, [(i, raw(new, i)) for i in range(len(new.chunks))]) == data, "Round trip mismatch")
    return len(ids)


def crc64(payload):
    """CRC64/XZ checksum used in RDAR file directories."""
    c = 0xFFFFFFFFFFFFFFFF
    for b in payload:
        c ^= b
        for _ in range(8):
            c = (c >> 1) ^ (0xC96C5795D7870F42 if c & 1 else 0)
    return c ^ 0xFFFFFFFFFFFFFFFF


def package(data, time, dependencies):
    def page(n):
        return (n + 4095) & ~4095

    packed = sector25.kraken_pack(data)
    index = page(4096 + len(packed))
    deps = len(dependencies) // 8
    entry = ENTRY.pack(RIDE, time, 0, 0, 1, 0, deps, hashlib.sha1(data).digest())
    segment = SEGMENT.pack(4096, len(packed), len(data))
    payload = struct.pack("<III", 1, 1, deps) + entry + segment + dependencies
    table = struct.pack("<IIQ", 8, len(payload) + 8, crc64(payload)) + payload
    length = page(index + len(table))
    out = bytearray(length)
    HEADER.pack_into(out, 0, b"RDAR", 12, index, len(table), 0, 0, length)
    out[4096:4096 + len(packed)] = packed
    out[index:index + len(table)] = table
    require(sector25.kraken(bytes(out[4096:4096 + len(packed)])) == data, "Compression mismatch")
    require(digest(out) == MOD_SHA256, "Result differs from the verified archive")
    return bytes(out)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--game", type=Path, required=True, help="Local Cyberpunk 2077 installation directory")
    parser.add_argument("--output", type=Path, help="New local .archive file. Omit for read-only verification.")
    args = parser.parse_args()
    try:
        game = args.game.resolve(strict=True)
        if args.output is not None:
            out = args.output
            require(out.suffix.lower() == ".archive" and not out.exists() and not out.is_symlink(),
                    "Output must be a new .archive file")
            dest = out.resolve()
            if dest.is_relative_to(game):
                require(dest.parent == game / "archive/pc/mod" and dest.name == "cvr_padre_ride.archive",
                        "In the game directory use archive/pc/mod/cvr_padre_ride.archive")

        files = source(game)
        data, time, deps = files[RIDE]
        c, nd = inspect(data, files[PARENT][0])
        require(encode(c, [(i, raw(c, i)) for i in range(len(c.chunks))]) == data, "Source round trip failed")
        changed = encode(c, adapter(c, nd))
        count = verify(c, nd, changed)
        archive = package(changed, time, deps)
        print(f"Verified graph: {len(nd)} -> {count} nodes. Fact: {FACT}.")
        print(f"Archive bytes: {len(archive)} SHA256: {digest(archive)}")
        if args.output is not None:
            dest.parent.mkdir(parents=True, exist_ok=True)
            with dest.open("xb") as fp:
                fp.write(archive)
            require(dest.read_bytes() == archive, "Could not verify output")
            print(f"Local output: {dest}")
    except (OSError, ValueError, struct.error) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
