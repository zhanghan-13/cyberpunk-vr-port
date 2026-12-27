"""Build the optional Streetkid ride shortcut from the user's own Cyberpunk 2077 PC 2.51 files.

Run with --game GAME_DIRECTORY to verify the branch in memory. Pass --output FILE.archive
to save a private local override. Never redistribute the generated archive. This tool writes
no game scripts or saves and does not choose any dialogue options.
"""

import argparse
import copy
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
MOD_SHA256 = "945809e4a2a587d2aa326125a67f9e49399b860f978879702d26974e1981d4be"


def require(test, message):
    if not test:
        raise ValueError(message)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def source(game, digests=SEGMENT_SHA256):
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
        require(
            magic == b"RDAR" and ver == 12 and pos + size <= length == base.stat().st_size and size < 100_000_000,
            "Unexpected archive header",
        )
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
            if key not in digests:
                continue
            require(inline == 0 and s0 + 1 == s1 <= m and d0 <= d1 <= d, "Unknown resource layout")
            off, stored, raw_size = SEGMENT.unpack_from(table, segments + SEGMENT.size * s0)
            require(off + stored <= pos and stored <= raw_size < 4_194_304, "Invalid segment")
            fp.seek(off)
            packed = fp.read(stored)
            require(digest(packed) == digests[key], "Modified game resource")
            data = sector25.kraken(packed)
            require(len(data) == raw_size and hashlib.sha1(data).digest() == sha, "Resource mismatch")
            files[key] = (data, time, table[deps + 8 * d0 : deps + 8 * d1])
    require(files.keys() == digests.keys() and sector25.fnv1a64(SCENE) == RIDE, "Wrong resources")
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
    return [
        [
            (q["nodeId"]["id"], q["isockStamp"]["name"], q["isockStamp"]["ordinal"])
            for q in s.get("destinations", [])
        ]
        for s in sockets
    ]


def inspect(graph, quest):
    c = cr2w_read.Cr2w(graph)
    q = cr2w_read.Cr2w(quest)
    nd = nodes(c)
    require(len(nd) == 269 and len(c.chunks) == 2126 and not c.buffers, "Expected 2.51 scene data")
    require(props(c, 0)["version"] == 5 and SCENE in q.imports, "Unexpected version or parent")
    require(
        targets(c, nd, 801)[0] == [(875, 0, 1), (1863, 0, 1)]
        and props(c, nd[801])["options"][0]["caption"] == "get in",
        "Unknown boarding action",
    )
    require(
        targets(c, nd, 362)[0] == [(1325, 0, 0), (1332, 0, 1)] and targets(c, nd, 1332)[0] == [(88, 0, 1)],
        "Unexpected checkpoint route",
    )
    require(props(c, 1467)["entityReference"]["reference"] == "#q000_kid_spwn_jump_down", "Unknown marker")
    require(props(c, 267)["realPath"].endswith("/10_go_inside_elevator"), "Unknown objective")
    require(
        props(q, 551)["sceneFile"]["$ref"] == SCENE and not props(q, 567).get("connections"),
        "Unknown parent exit wiring",
    )
    require(props(c, 1986)["factName"] == "q000_kid_01c_ft", "Unexpected exit condition")
    return c, nd


def raw(c, i):
    _, _, _, size, pos, _, _ = c.chunks[i]
    return c.d[pos : pos + size]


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
        return obj(
            field(c, "nodeId", "scnNodeId", obj(field(c, "id", "Uint32", u32(item["nodeId"]["id"])))),
            field(c, "isockStamp", "scnInputSocketStamp", stamp(**item["isockStamp"])),
        )

    parts = []
    for s in links:
        attrs = [field(c, "stamp", "scnOutputSocketStamp", stamp(**s["stamp"]))]
        if s.get("destinations"):
            encoded = array([dest(v) for v in s["destinations"]])
            attrs.append(field(c, "destinations", "array:scnInputSocketId", encoded))
        parts.append(obj(*attrs))
    return array(parts)


def outputs(*groups):
    return [
        dict(
            stamp=dict(name=0, ordinal=i),
            destinations=[dict(nodeId=dict(id=k), isockStamp=dict(name=0, ordinal=o)) for k, o in dests],
        )
        for i, dests in enumerate(groups)
    ]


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
        graph.append(
            add(
                src,
                nodeId=obj(field(c, "id", "Uint32", u32(k))),
                outputSockets=socket_bytes(c, outputs(*links)),
                questNode=handle(new_q),
            )
        )

    src = nd[801]
    sockets = props(c, src)["outputSockets"]
    require(
        edit(c, raw(c, src), outputSockets=socket_bytes(c, sockets)) == raw(c, src), "Unknown socket serialization"
    )
    sockets[0] = outputs([(4101, 1)])[0]
    chunks[src] = (src, edit(c, raw(c, src), outputSockets=socket_bytes(c, sockets)))
    chunks[1] = (1, edit(c, raw(c, 1), graph=array([handle(i) for i in graph])))
    return chunks


def encode(c, chunks, prefix=None):
    if prefix is None:
        prefix = c.d[: c.tables[4][0]]
    table_at = len(prefix)
    body_at = table_at + CHUNK.size * len(chunks)
    require(not any(any(row) for row in c.tables[5:]), "Unsupported buffer tables")
    buf = bytearray(prefix)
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
    require(
        all(raw(c, i) == raw(new, i) for i in range(len(c.chunks)) if i not in (1, nd[801])),
        "Unexpected original node edit",
    )
    require(
        targets(new, ids, 801)[0] == [(4101, 0, 1)] and targets(new, ids, 801)[1:] == targets(c, nd, 801)[1:],
        "Wrong option affected",
    )
    for k, src, links in PLAN:
        d = props(new, ids[k])
        q = props(new, d["questNode"])
        require(q["id"] == k and d["isockMappings"] == props(c, nd[src])["isockMappings"], "Input mismatch")
        require(
            targets(new, ids, k) == [[(n, 0, o) for n, o in group] for group in links], "Branch wiring mismatch"
        )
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
            require(
                props(new, q["type"])["factName"] == ("q000_padre_char_entry", "padre_met")[k - 4108],
                "Wrong contact fact",
            )
    require(targets(new, ids, 4101)[1] == targets(c, nd, 801)[0], "Default path changed")
    require(targets(new, ids, 4109) == targets(c, nd, 362), "Destination mismatch")
    require(encode(new, [(i, raw(new, i)) for i in range(len(new.chunks))]) == data, "Round trip mismatch")
    return len(ids)


ACTIVE = "cvr_padre_in_car"
REQUEST = "cvr_padre_skip_now"
# Name IDs in the 2.51 name table
EXTRA = {
    "questWorldDataManagerNodeDefinition": 1142232486,
    "handle:questIWorldDataManagerNodeType": 1582501076,
    "questPrefetchStreaming_NodeTypeV2": 3583072926,
    "prefetchPositionRef": 619985999,
    "StopWorkspot": 3052202416,
    "instant": 1144758226,
    "questEntityManagerMountPuppet_NodeType": 2538287720,
    "questEntityManagerNodeDefinition": 376485007,
    "assign": 4158234705,
    "handle:questIEntityManager_NodeType": 3968926292,
}


def insert_names(c, additions):
    strings, names, imports, properties = [bytearray(c.d[c.tables[j][0] : c.tables[j + 1][0]]) for j in range(4)]
    for label, h in additions.items():
        if label in c.names:
            continue
        c.names.append(label)
        names += struct.pack("<II", len(strings), h)
        strings += label.encode("ascii") + b"\0"
    buf = bytearray(c.d[:160])
    for i, (table, stride) in enumerate([(strings, 1), (names, 8), (imports, 8), (properties, 16)]):
        require(len(table) % stride == 0, "Unknown record size")
        struct.pack_into("<III", buf, 40 + 12 * i, len(buf), len(table) // stride, zlib.crc32(table))
        buf += table
    return buf


def textprop(name):
    b = name.encode("ascii")
    require(0 < len(b) < 64, "not a short string")
    return bytes([128 + len(b)]) + b


def ride_graph(c, base, chunks):
    # Extend the existing optional boarding path with an independent
    # listener. It can only receive a request on the normal ride path.
    original = c
    c = copy.copy(original)
    c.names = list(original.names)
    c.chunks = list(original.chunks)
    prefix = insert_names(c, EXTRA)
    allnodes = props(cr2w_read.Cr2w(encode(c, chunks)), 1)["graph"]
    ids = dict(base)

    def add(template, data=None, **kw):
        if data is None:
            data = raw(c, template)
        data = edit(c, data, **kw) if kw else data
        chunks.append((template, data))
        return len(chunks) - 1

    def ref(i):
        return u32(i + 1)

    def new(k, src, dests, **propset):
        require(k not in ids, "id collision")
        src_i = base[src]
        ids[k] = add(
            src_i, nodeId=obj(field(c, "id", "Uint32", u32(k))), outputSockets=socket_bytes(c, dests), **propset
        )
        allnodes.append(ids[k])

    def qnode(k, src, links, make=None):
        qi = props(c, base[src])["questNode"]
        v = props(c, qi)
        sockets = array([ref(add(s)) for s in v["sockets"]])
        kv = make(v) if make else {"type": ref(add(v["type"]))}
        qcopy = add(qi, sockets=sockets, id=u16(k), **kv)
        new(k, src, outputs(*links), questNode=ref(qcopy))

    def branch(k, extra):
        i = base[k]
        sockets = props(c, i)["outputSockets"]
        require(edit(c, raw(c, i), outputSockets=socket_bytes(c, sockets)) == raw(c, i), "unsupported links")
        sockets[0].setdefault("destinations", [])
        sockets[0]["destinations"] += outputs(extra)[0]["destinations"]
        chunks[i] = (i, edit(c, raw(c, i), outputSockets=socket_bytes(c, sockets)))

    def setflag(k, name, on, links):
        qnode(k, 991 if on else 1063, [links], lambda v: {"type": ref(add(v["type"], factName=textprop(name)))})

    def pause(k, name, links):
        def build(v):
            cmp = add(583, factName=textprop(name))
            return {"condition": ref(add(v["condition"], type=ref(cmp)))}

        qnode(k, 1871, [links], build)

    def cut(k, scenes, quest, after=()):
        slots = outputs(list(after), [])
        slots[1]["stamp"] = dict(name=1, ordinal=0)
        slots[1]["destinations"] = [
            dict(nodeId=dict(id=j), isockStamp=dict(name=1 if j in scenes else 0, ordinal=0))
            for j in [*scenes, *quest]
        ]
        new(k, 1865, slots)

    def delay(k, ms, links):
        def build(v):
            typ = add(2097, miliseconds=u32(ms))
            return {"condition": ref(add(v["condition"], type=ref(typ)))}

        qnode(k, 1957, [links], build)

    def release(k):
        def build(v):
            payload = obj(
                field(c, "function", "questUseWorkspotNodeFunctions", u16(c.names.index("StopWorkspot"))),
                field(c, "finishAnimation", "Bool", b"\0"),
                field(c, "instant", "Bool", b"\1"),
                field(c, "isPlayer", "Bool", b"\1"),
            )
            return {"paramsV1": ref(add(1031, payload))}

        qnode(k, 851, [[], []], build)

    def typed(cls, data):
        c.chunks.append((c.names.index(cls), 0, 0, 0, 0, 0, 0))
        return add(len(c.chunks) - 1, data)

    def unmount(k, links):
        def entity(node, name=None):
            attrs = [field(c, "reference", "NodeRef", textprop(node))]
            if name:
                attrs.append(field(c, "names", "array:CName", array([u16(c.names.index(name))])))
            return obj(*attrs)

        val = typed(
            "questEntityManagerMountPuppet_NodeType",
            obj(
                field(c, "parentRef", "gameEntityReference", entity("#q000_padre_car", "q000_kid_padre_car")),
                field(c, "childRef", "gameEntityReference", entity("#player")),
                field(c, "slotName", "CName", u16(c.names.index("seat_back_right"))),
                field(c, "assign", "Bool", b"\0"),
                field(c, "isInstant", "Bool", b"\1"),
            ),
        )
        sockets = array([ref(add(s)) for s in props(c, 1075)["sockets"]])
        ctrl = typed(
            "questEntityManagerNodeDefinition",
            obj(
                field(c, "sockets", "array:handle:graphGraphSocketDefinition", sockets),
                field(c, "id", "Uint16", u16(k)),
                field(c, "type", "handle:questIEntityManager_NodeType", ref(val)),
            ),
        )
        new(k, 875, outputs(links), questNode=ref(ctrl))

    def prefetch(k):
        val = typed(
            "questPrefetchStreaming_NodeTypeV2",
            obj(field(c, "prefetchPositionRef", "NodeRef", textprop("#q000_kid_spwn_jump_down"))),
        )
        sockets = array([ref(add(s)) for s in props(c, 1075)["sockets"]])
        ctrl = typed(
            "questWorldDataManagerNodeDefinition",
            obj(
                field(c, "sockets", "array:handle:graphGraphSocketDefinition", sockets),
                field(c, "id", "Uint16", u16(k)),
                field(c, "type", "handle:questIWorldDataManagerNodeType", ref(val)),
            ),
        )
        new(k, 875, outputs([]), questNode=ref(ctrl))

    # First request on the actual "need a ride" response, before the walk
    # to the door. Refresh when boarding becomes available and on boarding
    # itself, including saves loaded at the door after the first cue.
    prefetch(4220)
    prefetch(4221)
    prefetch(4222)
    branch(8, [(4222, 1)])
    branch(13, [(4220, 1)])
    ride_sections = [
        61,
        63,
        191,
        1387,
        168,
        192,
        1606,
        1604,
        171,
        198,
        1598,
        193,
        174,
        199,
        1608,
        200,
        1610,
        1600,
        1602,
        1122,
        1615,
        206,
        176,
        1567,
        828,
        177,
        1619,
        182,
        611,
        186,
        224,
        1583,
        215,
        216,
        223,
        1573,
        1588,
        627,
        628,
        230,
    ]
    ride_jobs = [277, 1419, 239, 1661, 430, 1613, 1129, 1617, 469, 473, 1957, 1955, 1959, 851, 865]
    branch(234, [(4201, 1), (4221, 1)])
    setflag(4201, ACTIVE, True, [(4202, 1)])
    pause(4202, REQUEST, [(4203, 1)])
    setflag(4203, REQUEST, False, [(4204, 1)])
    setflag(4204, ACTIVE, False, [(4205, 0), (4206, 1), (1517, 1), (991, 1), (4214, 1)])
    # Mirror the exact drive-start and clear a live roadside encounter, without
    # simulating either the optional reply or the player's street-talk choice.
    qnode(4214, 1063, [[]])
    cut(4205, ride_sections, ride_jobs)
    qnode(4206, 878, [[(4207, 1), (4208, 1)]])
    release(4207)
    delay(4208, 130, [(4209, 1)])
    unmount(4209, [(4213, 1)])
    delay(4213, 370, [(4105, 3)])
    # Normal exit must always retire the watcher, even if no skip was used.
    branch(230, [(4210, 0), (4211, 1)])
    cut(4210, [], [4202])
    setflag(4211, ACTIVE, False, [(4212, 1)])
    setflag(4212, REQUEST, False, [])
    chunks[1] = (1, edit(c, raw(c, 1), graph=array([ref(i) for i in allnodes])))
    data = encode(c, chunks, prefix)
    nxt = cr2w_read.Cr2w(data)
    ix = nodes(nxt)
    require(len(ix) == len(allnodes) == 295 and ix == ids | {k: ix[k] for k, _, _ in PLAN}, "Unexpected new graph")
    touched = {1, base[801], base[8], base[13], base[234], base[230]}
    require(
        all(raw(original, i) == raw(nxt, i) for i in range(len(original.chunks)) if i not in touched),
        "Unexpected ride edit",
    )
    for j, extra in [
        (8, [(4222, 0, 1)]),
        (13, [(4220, 0, 1)]),
        (234, [(4201, 0, 1), (4221, 0, 1)]),
        (230, [(4210, 0, 0), (4211, 0, 1)]),
    ]:
        sockets = targets(original, base, j)
        sockets[0] += extra
        require(targets(nxt, ix, j) == sockets, "Lost original ride output")

    def value(k):
        return props(nxt, props(nxt, props(nxt, ix[k])["questNode"])["type"])

    for key in [4201, 4203, 4204, 4211, 4212]:
        v = value(key)
        require(
            v["factName"] == (REQUEST if key in (4203, 4212) else ACTIVE)
            and v["setExactValue"]
            and v.get("value", 1) == int(key == 4201),
            "Bad request lifetime",
        )
    wait = props(nxt, props(nxt, ix[4202])["questNode"])
    require(
        props(nxt, props(nxt, wait["condition"])["type"])
        == dict(factName=REQUEST, value=1, comparisonType="GreaterOrEqual"),
        "Wrong trigger",
    )
    require(
        targets(nxt, ix, 4210) == [[], [(4202, 0, 0)]] and targets(nxt, ix, 4213) == [[(4105, 0, 3)]],
        "Invalid exit",
    )
    require(value(4206) == value(878) and value(4214) == value(1063), "Missing ride cleanup")
    dismount = value(4209)
    require(
        not dismount["assign"]
        and dismount["isInstant"]
        and dismount["childRef"]["reference"] == "#player"
        and dismount["parentRef"]["reference"] == "#q000_padre_car"
        and dismount["slotName"] == "seat_back_right",
        "Wrong seat",
    )
    require(
        value(4220) == value(4221) == value(4222) == dict(prefetchPositionRef="#q000_kid_spwn_jump_down"),
        "Wrong streaming target",
    )
    require(
        targets(nxt, ix, 4205)[1] == [(i, 1, 0) for i in ride_sections] + [(i, 0, 0) for i in ride_jobs],
        "Wrong section cleanup",
    )
    require(encode(nxt, [(i, raw(nxt, i)) for i in range(len(nxt.chunks))]) == data, "Ride round trip failed")
    return data


def crc64(payload):
    """CRC64/XZ checksum used in RDAR file directories."""
    c = 0xFFFFFFFFFFFFFFFF
    for b in payload:
        c ^= b
        for _ in range(8):
            c = (c >> 1) ^ (0xC96C5795D7870F42 if c & 1 else 0)
    return c ^ 0xFFFFFFFFFFFFFFFF


def package(resources, expected):
    """One regular, page-aligned segment per locally edited resource."""

    def page(n):
        return (n + 4095) & ~4095

    count = len(resources)
    out = bytearray(4096)
    entries, segments, dependencies = bytearray(), bytearray(), bytearray()
    for i, (key, (data, stamp, refs)) in enumerate(sorted(resources.items())):
        packed = sector25.kraken_pack(data)
        require(len(refs) % 8 == 0 and sector25.kraken(packed) == data, "Compression mismatch")
        first = len(dependencies) // 8
        dependencies += refs
        entries += ENTRY.pack(key, stamp, 0, i, i + 1, first, len(dependencies) // 8, hashlib.sha1(data).digest())
        segments += SEGMENT.pack(len(out), len(packed), len(data))
        out += packed
        out += bytes(page(len(out)) - len(out))
    payload = struct.pack("<III", count, count, len(dependencies) // 8) + entries + segments + dependencies
    table = struct.pack("<IIQ", 8, len(payload) + 8, crc64(payload)) + payload
    index = len(out)
    length = page(index + len(table))
    HEADER.pack_into(out, 0, b"RDAR", 12, index, len(table), 0, 0, length)
    out += table
    out += bytes(length - len(out))
    require(digest(out) == expected, f"Result differs from the verified archive ({digest(out)})")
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
            require(
                out.suffix.lower() == ".archive" and not out.exists() and not out.is_symlink(),
                "Output must be a new .archive file",
            )
            dest = out.resolve()
            if dest.is_relative_to(game):
                require(
                    dest.parent == game / "archive/pc/mod" and dest.name == "cvr_padre_ride.archive",
                    "In the game directory use archive/pc/mod/cvr_padre_ride.archive",
                )

        files = source(game)
        data, time, deps = files[RIDE]
        c, nd = inspect(data, files[PARENT][0])
        require(encode(c, [(i, raw(c, i)) for i in range(len(c.chunks))]) == data, "Source round trip failed")
        chunks = adapter(c, nd)
        verify(c, nd, encode(c, chunks))
        changed = ride_graph(c, nd, chunks)
        count = len(nodes(cr2w_read.Cr2w(changed)))
        archive = package({RIDE: (changed, time, deps)}, MOD_SHA256)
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
