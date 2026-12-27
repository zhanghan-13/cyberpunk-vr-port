"""Bind the VR Menu shortcut to authored Skip Ride and Skip Travel conditions.

Read-only unless --output names a new local archive. Run only against an owned
PC 2.51 installation. Never distribute the locally generated game resources.
"""

import argparse
import json
from pathlib import Path
import struct

import padre as asset
from padre import array, edit, field, obj, props, raw, require, u16, u32

# One unique, positive channel per authored gate. The graph announces that
# channel when it shows the skip tooltip. Only the matching wait may accept
# channel+1000. Normal completion and the original hide paths reset the flag.
FACT = "cvr_ride_channel"
SKIP_LABELS = {"LocKey#43536", "LocKey#43537", "LocKey#45501", "LocKey#51076", "LocKey#78506"}
ARCHIVE = "cvr_ride_controls.archive"
MOD_SHA256 = "46e45a15a13c9b59bf45b06c33fc1f4c8dc9c5d7c89adb51a35ea7bdf8ab1ccb"
# File identifiers, hashes of the original packed segments and the exact
# tooltip chunks audited in this version. No dialogue, subtitle or asset data.
RESOURCES = {
    17419084107308988495: (
        "q204_04_to_music_store.scene",
        "1d8294e9da6c69b76493778c29482e8fb57ab9103e1742a5782e80088c875c6a",
        [545],
    ),
    11128453836400580366: (
        "q204_06_to_columbarium.scene",
        "aa3a16328b0c62ed46d37eb0c35bda5e995e4536fe038a7fe6a166d74d2ed4c6",
        [427],
    ),
    2835316035386846529: (
        "q103_06a_camp_drive.scene",
        "da8264b4c2699ddc7a6c34f00a0c87ee80ad9b165d446fc1e85aa449f101eee6",
        [477],
    ),
    1511581396208514822: (
        "q103_07_ghost_town_drive.scene",
        "2078fa8bb7c8ddcc8793521332962e754287254df0da39008fa58d8b3addb9fc",
        [2037],
    ),
    7128786363300631611: (
        "q103_13_roadhouse_drive.scene",
        "58ddf42453bd43d558ae4fc2ce3cfbe85acfb5c1197cd66d77097671bb1863fa",
        [329],
    ),
    3701297971667726923: (
        "q104_01b_calibration.scene",
        "c62a4094bed31e05048e0f111ce5eeb7bf548de7e616b3a432be00d80b2e7dc4",
        [1744],
    ),
    1257935336234164995: (
        "q105_07_judy_braindance.scene",
        "644438bdf35f5809be6d1b9cb2fc63a1d648a674c9fff3a1cca0b864f59fb1b3",
        [1726],
    ),
    12613048124650780028: (
        "q112_00b_secret_meeting.scene",
        "7ca912b83b3804e8907118dc552dad5b94d8a5c729f97ca38f9db907b9e35f76",
        [1872],
    ),
    63665972291526636: (
        "q001_00f_ride_with_jackie.scene",
        "2a50acb3508c929751a6b75346b9e389317dd3a6da38320591902677910bb3db",
        [456],
    ),
    277564091781657389: (
        "q001_03a_jackie_dex_intro.scene",
        "ddb4518277760330e3638894b8d85c7096dd4ae8d9f2dde6e8a510013bd78668",
        [1184],
    ),
    12030423362201489264: (
        "q005_02_cab_ride.scene",
        "9a3b1a62d3db87ebf0120fa37aa2ce70353a70fab5c51376a2b16f031de90faf",
        [887],
    ),
    5924996332316903186: (
        "mq056.questphase",
        "8d1cab09f04890c614519b34662cd326e092992b7a98d0eb25d5dd6064d87625",
        [4312],
    ),
    17366777720045351061: (
        "sq004_07_chase.scene",
        "ea7a5bd137600dd2a92ccaa63bec9c13389774cfcd9396458ed4087651791532",
        [1859],
    ),
    1054981947214695919: (
        "sq011_08_nancy_saved.scene",
        "772ba8b4e73f06db01475effac43cc3a12fea8ce32cc1eedfd022497f70e9a4d",
        [714],
    ),
    18343378653249366029: (
        "sq012_the_law_sex_shop.questphase",
        "6a9a5f6944c9066de22320ecaec98d2d88c7e69a95a37c5b34f5a1fa473a0d06",
        [585, 1326],
    ),
    2917398987603968563: (
        "sq012_thelaw_meeting_river.questphase",
        "c78116dc54d116b84fddbcf8f3c636fc878bf4abb485db68cb6ae989c08caf86",
        [251, 373],
    ),
    16755933052207940997: (
        "sq017_03_freeway_drive.scene",
        "2cbaa163d1b0b48cbcd215d65e95b1653e5ec2fdfcbac4b03190388cb18775f1",
        [209],
    ),
    7452781089240798656: (
        "sq021_02_ride.scene",
        "3719ded5796a43a19d0c30506fa9595bc3e7caa6a37240b024f09e8b209c01d5",
        [257],
    ),
    7560161326008115333: (
        "sq021_11_finale.scene",
        "e19833d916287e16a34c4ca74784fb96613fe4d3c32bf54577c6f64a81a64e8b",
        [2612],
    ),
    12069726118751763638: (
        "sq021_13_wrong_farm.scene",
        "640875445d5ab5d536f7f9a0ef840331fd9c83e878f5289b9ca97a5e67187961",
        [257],
    ),
    354212459726873061: (
        "sq023_02_ride_gloria.scene",
        "c24557cd9a50dfcebb214591f8efaf262142027433cc738056cbc6df6f6c9b61",
        [688, 760],
    ),
    7928443326250707358: (
        "sq024_03_badlands_race.questphase",
        "b33bf02b244a6aa63e4188efc610abe423659854c9dc8cf911f0170253f3791d",
        [4540],
    ),
    14706035606494953733: (
        "sq024_04_city_center_race.questphase",
        "cc512da29a80c276a337d893c2b175cf21e695b7fe17914197059b3f8b01a000",
        [4207],
    ),
    16856794109987843393: (
        "sq024_06_bar_ending.scene",
        "4a95bc705bbe2c73b0c37786d52822aa167f12c70fea0d4c18ae8c3123605a64",
        [119],
    ),
    7195619021530975845: (
        "sq027_03a_chats_to_locomotive.scene",
        "0ca882f4942713bce1818bdb7714137cdc1c7ff893c0a095b0a21217f486e040",
        [274],
    ),
    4702475316798676673: (
        "sq027_05_ambush.scene",
        "33268f89e1d5117538e5598c2de1dbf1d37a152a3670ff741ad7cf79e975977a",
        [1883],
    ),
    13988450382775696345: (
        "sq028_04_destructive_tendencies.scene",
        "bd884ff9599c8ed2f61692f06cecb077196f733f5374ca7e54c8e1b226a31923",
        [918],
    ),
    9723164814302878897: (
        "sq031_02b_rogue_afterlife.scene",
        "95fb7b80132158e8b6e933ba7d5a95f32063584d33988a3445ae8d70d93e4533",
        [1066],
    ),
}
# Additional type table IDs from this same game version.
EXTRA = {
    "String": 2355089876,
    "Bool": 1067277626,
    "Int32": 218564170,
    "questFactsDBManagerNodeDefinition": 2054136630,
    "handle:questIFactsDBManagerNodeType": 2291951601,
    "questSetVar_NodeType": 537156734,
    "factName": 1802750199,
    "questFactsDBCondition": 3133365890,
    "handle:questIFactsDBConditionType": 4026390497,
    "questVarComparison_ConditionType": 3899907454,
    "value": 1275916670,
    "comparisonType": 623696352,
    "EComparisonType": 2122624477,
    "setExactValue": 2242694816,
    "questLogicalCondition": 1844024721,
    "conditions": 2554576042,
    "array:handle:questIBaseCondition": 2270060382,
    "operation": 4225468381,
    "questLogicalOperation": 1846293254,
    "OR": 3165637667,
    "Equal": 2875217458,
}


def ref(i):
    return u32(i + 1)


class Graph:
    def __init__(self, data, phase):
        self.c = c = asset.cr2w_read.Cr2w(data)
        self.chunks = [(i, raw(c, i)) for i in range(len(c.chunks))]
        require(asset.encode(c, self.chunks) == data, "Unexpected input encoding")
        self.prefix = asset.insert_names(c, EXTRA)
        self.phase = phase
        self.parents = {}
        self.ids = {}
        self.index = {}
        self.touched = set()
        if phase:
            for j in range(len(c.chunks)):
                if self.cls(j) == "questGraphDefinition":
                    for i in props(c, j)["nodes"]:
                        self.parents[i] = j
                        for s in props(c, i).get("sockets", []):
                            self.index[s] = i
        else:
            self.ids = asset.nodes(c)
            self.parents = {props(c, i)["questNode"]: i for i in self.ids.values() if "questNode" in props(c, i)}
        self.next_id = 1 + max([*self.ids, *(props(c, i).get("id", 0) for i in self.parents)])
        self.additions = {}
        self.markers = []
        self.gates = []

    def cls(self, i):
        return self.c.names[self.c.chunks[i][0]]

    def add(self, typ, payload):
        c = self.c
        c.chunks.append((c.names.index(typ), 0, 0, 0, 0, 0, 0))
        self.chunks.append((len(c.chunks) - 1, payload))
        return len(self.chunks) - 1

    def change(self, i, **kw):
        require(i not in self.touched, "Conflicting changes")
        self.touched.add(i)
        self.chunks[i] = (i, edit(self.c, raw(self.c, i), **kw))

    def destinations(self, i):
        c = self.c
        if self.phase:
            (output,) = [s for s in props(c, i)["sockets"] if props(c, s)["name"] == "Out"]
            return [self.index[props(c, link)["destination"]] for link in props(c, output).get("connections", [])]
        parent = self.parents[i]
        (group,) = asset.targets(c, self.ids, props(c, parent)["nodeId"]["id"])
        return [props(c, self.ids[n])["questNode"] for n, s, o in group if s == 0 and o == 1]

    def gate(self, tip, channel):
        c = self.c
        require(
            self.cls(tip) == "questShowCustomTooltip_NodeType"
            and props(c, tip).get("setTooltip", True)
            and props(c, tip).get("inputAction") == "Exit"
            and props(c, tip)["text"]["value"] in SKIP_LABELS,
            "Not a ride/travel tooltip",
        )
        (show,) = [i for i in self.parents if props(c, i).get("type") == tip]
        (wait,) = self.destinations(show)
        require(self.cls(wait) == "questPauseConditionNodeDefinition", "Expected an immediate input wait")
        original = props(c, wait)["condition"]
        action = props(c, original)["type"]
        require(
            self.cls(original) == "questSystemCondition"
            and self.cls(action) == "questInputAction_ConditionType"
            and props(c, action) == {"inputAction": "Exit"},
            "Unknown input gate",
        )
        # Preserve the original wait, pause/cut wiring, controller/keyboard
        # Exit option and all of its outputs. Only add an alternative condition.
        check = self.add(
            "questVarComparison_ConditionType",
            obj(
                field(c, "factName", "String", asset.textprop(FACT)),
                field(c, "value", "Int32", u32(channel + 1000)),
                field(c, "comparisonType", "EComparisonType", u16(c.names.index("Equal"))),
            ),
        )
        fact = self.add(
            "questFactsDBCondition", obj(field(c, "type", "handle:questIFactsDBConditionType", ref(check)))
        )
        either = self.add(
            "questLogicalCondition",
            obj(
                field(c, "operation", "questLogicalOperation", u16(c.names.index("OR"))),
                field(c, "conditions", "array:handle:questIBaseCondition", array([ref(original), ref(fact)])),
            ),
        )
        self.change(wait, condition=ref(either))
        self.gates.append((wait, original, channel))
        self.marker(show, channel)
        self.marker(wait, 0)

    def hide(self):
        c = self.c
        for i, parent in self.parents.items():
            if self.phase and parent not in self.additions:
                continue
            tip = props(c, i).get("type")
            if not isinstance(tip, int) or self.cls(tip) != "questShowCustomTooltip_NodeType":
                continue
            v = props(c, tip)
            if v.get("inputAction") == "Exit" and not v.get("setTooltip", True):
                self.marker(i, 0)

    def marker(self, source, value):
        c = self.c
        k = self.next_id
        self.next_id += 1
        require(k < 65536, "No free node IDs")
        # Passive parallel output, with no route back into the quest.
        if self.phase:
            (output,) = [s for s in props(c, source)["sockets"] if props(c, s)["name"] == "Out"]
            links = props(c, output).get("connections", [])
            link = len(self.chunks)
            self.change(output, connections=array([ref(i) for i in [*links, link]]))
            self.add(
                "graphGraphConnectionDefinition",
                obj(
                    field(c, "source", "whandle:graphGraphSocketDefinition", ref(output)),
                    field(c, "destination", "whandle:graphGraphSocketDefinition", ref(link + 2)),
                ),
            )

            def socket(name, typ, extra=b""):
                return ref(
                    self.add(
                        "questSocketDefinition",
                        obj(
                            field(c, "name", "CName", u16(c.names.index(name))),
                            extra,
                            field(c, "type", "questSocketType", u16(c.names.index(typ))),
                        ),
                    )
                )

            sockets = [
                socket("CutDestination", "CutDestination"),
                socket(
                    "In",
                    "Input",
                    field(c, "connections", "array:handle:graphGraphConnectionDefinition", array([ref(link)])),
                ),
                socket("Out", "Output"),
            ]
        else:
            parent = self.parents[source]
            # Show and pause nodes have the same single-in/single-out schema
            # as a SetVar. Never reuse a socket with an existing connection.
            sockets = []
            for s in props(c, source)["sockets"]:
                require(not props(c, s).get("connections"), "Unexpected external socket")
                sockets.append(ref(self.add("questSocketDefinition", raw(c, s))))
            groups = props(c, parent)["outputSockets"]
            require(
                len(groups) == 1
                and edit(c, raw(c, parent), outputSockets=asset.socket_bytes(c, groups)) == raw(c, parent),
                "Unexpected output serialization",
            )
            groups[0].setdefault("destinations", []).extend(asset.outputs([(k, 1)])[0]["destinations"])
            self.change(parent, outputSockets=asset.socket_bytes(c, groups))

        setvar = self.add(
            "questSetVar_NodeType",
            obj(
                field(c, "factName", "String", asset.textprop(FACT)),
                field(c, "value", "Int32", u32(value)),
                field(c, "setExactValue", "Bool", b"\x01"),
            ),
        )
        ctrl = self.add(
            "questFactsDBManagerNodeDefinition",
            obj(
                field(c, "sockets", "array:handle:graphGraphSocketDefinition", array(sockets)),
                field(c, "id", "Uint16", u16(k)),
                field(c, "type", "handle:questIFactsDBManagerNodeType", ref(setvar)),
            ),
        )
        if self.phase:
            self.additions.setdefault(self.parents[source], []).append(ctrl)
        else:
            require(
                props(c, parent)["isockMappings"] == ["CutDestination", "In"]
                and props(c, parent)["osockMappings"] == ["Out"],
                "Unexpected input mapping",
            )
            marker = self.add(
                "scnQuestNode",
                edit(
                    c,
                    raw(c, parent),
                    nodeId=obj(field(c, "id", "Uint32", u32(k))),
                    questNode=ref(ctrl),
                    outputSockets=asset.socket_bytes(c, asset.outputs([])),
                ),
            )
            self.additions.setdefault(1, []).append(marker)
        self.markers.append((source, k, ctrl, value))

    def finish(self):
        self.hide()
        c = self.c
        key = "nodes" if self.phase else "graph"
        for group, added in self.additions.items():
            old = props(c, group)[key]
            self.change(group, **{key: array([ref(i) for i in [*old, *added]])})
        data = asset.encode(c, self.chunks, self.prefix)
        new = asset.cr2w_read.Cr2w(data)
        require(
            asset.encode(new, [(i, raw(new, i)) for i in range(len(new.chunks))]) == data, "Bad output encoding"
        )
        ix = {} if self.phase else asset.nodes(new)
        for i in range(len(self.chunks)):
            if i not in self.touched:
                require(raw(new, i) == self.chunks[i][1], "Unrelated change")
        for wait, original, channel in self.gates:
            cond = props(new, wait)["condition"]
            require(new.names[new.chunks[cond][0]] == "questLogicalCondition", "Missing native condition")
            choice = props(new, cond)
            saved, fact = choice["conditions"]
            require(choice["operation"] == "OR" and saved == original, "Lost original Exit action")
            check = props(new, props(new, fact)["type"])
            require(check == dict(factName=FACT, value=channel + 1000, comparisonType="Equal"), "Channel mismatch")
            require(props(new, wait)["sockets"] == props(c, wait)["sockets"], "Changed other native outputs")
        for source, k, ctrl, value in self.markers:
            v = props(new, ctrl)
            require(
                v["id"] == k and props(new, v["type"]) == dict(factName=FACT, value=value, setExactValue=True),
                "Flag mismatch",
            )
            if self.phase:
                (output,) = [s for s in props(c, source)["sockets"] if props(c, s)["name"] == "Out"]
                wires = props(new, output)["connections"]
                require(wires[:-1] == props(c, output)["connections"], "Removed a native connection")
                dest = props(new, wires[-1])["destination"]
                require(
                    ctrl in props(new, self.parents[source])["nodes"]
                    and dest == v["sockets"][1]
                    and props(new, dest)["connections"] == [wires[-1]]
                    and props(new, wires[-1])["source"] == output,
                    "Bad phase marker",
                )
            else:
                owner = props(c, self.parents[source])["nodeId"]["id"]
                (original,) = asset.targets(c, self.ids, owner)
                require(
                    asset.targets(new, ix, owner) == [original + [(k, 0, 1)]]
                    and props(new, ix[k])["questNode"] == ctrl
                    and asset.targets(new, ix, k) == [[]],
                    "Bad scene marker",
                )
        return data


# Only dialogue, animation, look and camera events in explicitly listed
# sections. No interactive choices, quest sockets or mounting transitions.
PRESENTATION = {
    "scnDialogLineEvent",
    "scnAudioEvent",
    "scnPlaySkAnimEvent",
    "scnLookAtEvent",
    "scnChangeIdleAnimEvent",
    "scnLookAtAdvancedEvent",
    "scnIKEvent",
    "scneventsCameraParamsEvent",
    "scneventsSetAnimFeatureEvent",
    "scneventsSetAnimsetWeight",
    "scneventsPlayRidCameraAnimEvent",
    "scnPlayRidAnimEvent",
}
STORY_SHA256 = "34af173766bccbee1674e5a2a77412e948fdcdbe9962045e312e6830973f3e9e"


def unlock(data, selected):
    """Allow a normal user fast-forward. Never remove a scene or cut an event."""
    c = asset.cr2w_read.Cr2w(data)
    chunks = [(i, raw(c, i)) for i in range(len(c.chunks))]
    require(asset.encode(c, chunks) == data, "Unexpected story layout")
    prefix = asset.insert_names(c, {"allow_fully": 1646795773})
    index = asset.nodes(c)
    require(selected and len(set(selected)) == len(selected), "Missing or duplicate section")
    for j in selected:
        i = index[j]
        v = props(c, i)
        require(
            c.names[c.chunks[i][0]] == "scnSectionNode" and v.get("ffStrategy") == "block_fully",
            "Only authored section locks are eligible",
        )
        main, other = asset.targets(c, index, j)
        require(
            main
            and not other
            and not (
                set(v) - {"events", "ffStrategy", "outputSockets", "nodeId", "actorBehaviors", "sectionDuration"}
            ),
            "Unexpected section wiring or focus state",
        )
        events = {c.names[c.chunks[x][0]] for x in v["events"]}
        require(
            events and events <= PRESENTATION and 1300 <= v["sectionDuration"]["stu"] <= 90000,
            "Section contains gameplay events",
        )
        chunks[i] = (i, edit(c, raw(c, i), ffStrategy=u16(c.names.index("allow_fully"))))
    out = asset.encode(c, chunks, prefix)
    check = asset.cr2w_read.Cr2w(out)
    require(asset.nodes(check) == index and len(check.chunks) == len(c.chunks), "Story graph changed")
    touched = {index[j] for j in selected}
    for i in range(len(c.chunks)):
        value = raw(check, i)
        if i in touched:
            require(props(check, i)["ffStrategy"] == "allow_fully", "Section still locked")
            value = edit(check, value, ffStrategy=u16(c.names.index("block_fully")))
        require(value == raw(c, i), "Unrelated scene change")
    return out


def build(game, story=False):
    sections = {}
    digests = {key: sha for key, (_, sha, _) in RESOURCES.items()}
    if story:
        catalog = Path(__file__).with_name("story_sections.json")
        sections = {int(key): v for key, v in json.loads(catalog.read_text(encoding="utf-8")).items()}
        require(len(sections) == 71 and sum(len(v[2]) for v in sections.values()) == 472, "Unknown scene list")
        for key, (_, sha, _) in sections.items():
            require(digests.setdefault(key, sha) == sha, "Inconsistent resource builds")
    resources = asset.source(game, digests)
    for key, (_, _, selection) in sections.items():
        data, stamp, refs = resources[key]
        resources[key] = (unlock(data, selection), stamp, refs)
    channel = 0
    for key, (name, _, tips) in RESOURCES.items():
        data, stamp, refs = resources[key]
        graph = Graph(data, name.endswith(".questphase"))
        for i in tips:
            channel += 1
            graph.gate(i, channel)
        resources[key] = (graph.finish(), stamp, refs)
    require(channel == 31 and len(RESOURCES) == 28, "Unexpected set of ride offers")
    return asset.package(resources, STORY_SHA256 if story else MOD_SHA256)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--game", required=True, type=Path)
    parser.add_argument("--output", type=Path)
    parser.add_argument(
        "--story", action="store_true", help="Also allow fast-forward during 472 audited presentation sections"
    )
    args = parser.parse_args()
    try:
        game = args.game.resolve(strict=True)
        archive = build(game, args.story)
        if args.story:
            print("Verified 472 section locks in 71 local scenes, with all events and outputs intact.")
        print(f"31 verified native ride/travel gates in 28 resources. SHA256 {asset.digest(archive)}")
        if args.output is not None:
            dest = args.output.resolve()
            require(
                not args.output.is_symlink() and dest.suffix.lower() == ".archive" and not dest.exists(),
                "Use a new archive file",
            )
            if dest.is_relative_to(game):
                require(dest == game / "archive/pc/mod" / ARCHIVE, "Unexpected installation path")
            dest.parent.mkdir(parents=True, exist_ok=True)
            with dest.open("xb") as fp:
                fp.write(archive)
            require(dest.read_bytes() == archive, "Archive write failed")
    except (ValueError, OSError, struct.error) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
