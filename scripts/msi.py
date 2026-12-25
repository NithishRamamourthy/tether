"""Builds dist/Tether-<version>-x64.msi from the kit in dist/tether.

Started by scripts/package.ps1. Needs Python 3.12 on Windows: later versions have no msilib.
It takes the list of files from the program's own installer, so the two cannot differ.
"""

import ctypes
import re
import sys
import uuid
import warnings
from pathlib import Path

warnings.simplefilter("ignore", DeprecationWarning)
import msilib  # noqa: E402
from msilib import schema, sequence, text  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent
KIT = ROOT / "dist" / "tether"
VERSION = re.search(r'^version = "(\d+\.\d+\.\d+)"', (ROOT / "Cargo.toml").read_text(), re.M)[1]
OUT = ROOT / "dist" / f"Tether-{VERSION}-x64.msi"

# The same for all versions, and in crates/app/src/install/msi.rs.
FAMILY = "{7E0C1B52-3C0B-4B7E-9C55-5D0B8E1F6A42}"

# Custom actions
FILE, FOLDER = 18, 34  # Starts an installed file, or a command line in a folder.
IGNORE_ERRORS, NO_WAIT = 64, 128 + 64
LATER, ROLLBACK = 1024, 1024 + 256  # In the part that changes the system.
AS_SYSTEM = 2048
FAIL = 19

FIRST = "NOT Installed"
REMOVING = 'REMOVE="ALL"'
# An update removes the old version too, but must keep the service and its keys.
REMOVING_FOR_GOOD = f"{REMOVING} AND NOT UPGRADINGPRODUCTCODE"


def kit_files():
    source = (ROOT / "crates/app/src/install/files.rs").read_text(encoding="utf-8")
    listed = re.search(r"pub const KIT: \[&str; (\d+)\] = \[(.*?)\];", source, re.S)
    files = re.findall(r'"([^"]+)"', listed[2])
    assert len(files) == int(listed[1]), "the list of files was not understood"
    return files


def icon_file():
    """The icon inside tether.exe, as a file of its own for the list of installed apps."""
    k = ctypes.WinDLL("kernel32", use_last_error=True)
    for function in (k.LoadLibraryExW, k.FindResourceW, k.LoadResource, k.LockResource):
        function.restype = ctypes.c_void_p
    module = ctypes.c_void_p(k.LoadLibraryExW(str(KIT / "tether.exe"), None, 2))  # As data only.
    assert module, "tether.exe cannot be read"

    def resource(kind, name):
        found = ctypes.c_void_p(
            k.FindResourceW(module, ctypes.c_void_p(name), ctypes.c_void_p(kind))
        )
        assert found, "tether.exe has no icon"
        data = ctypes.c_void_p(k.LockResource(ctypes.c_void_p(k.LoadResource(module, found))))
        return ctypes.string_at(data, k.SizeofResource(module, found))

    group = resource(14, 1)
    count = int.from_bytes(group[4:6], "little")
    entries, pictures = b"", b""
    for number in range(count):
        entry = group[6 + 14 * number:][:14]
        picture = resource(3, int.from_bytes(entry[12:], "little"))
        entries += entry[:12] + (6 + 16 * count + len(pictures)).to_bytes(4, "little")
        pictures += picture
    k.FreeLibrary(module)
    path = ROOT / "target" / "tether.ico"
    path.write_bytes(group[:6] + entries + pictures)
    return path


def stable_id(name):
    """Windows Installer counts the users of each file by such an id, across versions."""
    return "{" + str(uuid.uuid5(uuid.UUID(FAMILY), name)).upper() + "}"


def add_files(db):
    cab = msilib.CAB("tether.cab")
    feature = msilib.Feature(db, "Tether", "Tether", "Everything", 1, directory="TETHERDIR")
    feature.set_current()
    root = msilib.Directory(db, None, None, str(KIT), "TARGETDIR", "SourceDir")
    programs = msilib.Directory(db, cab, root, ".", "ProgramFiles64Folder", ".")
    folders = {"": msilib.Directory(db, cab, programs, ".", "TETHERDIR", "Tether")}
    msilib.Directory(db, cab, root, ".", "ProgramMenuFolder", ".")
    ids = {}
    for number, file in enumerate(kit_files()):
        folder, _, name = file.rpartition("\\")
        if folder not in folders:
            folders[folder] = msilib.Directory(db, cab, folders[""], folder, folder, folder)
        component = f"File{number}"
        folders[folder].start_component(component, feature, 0, name, stable_id(file))
        ids[file] = (folders[folder].add_file(name), component)
    cab.commit(db)
    return ids


def add_actions(db, program, component):
    msilib.add_data(db, "Shortcut", [(
        "Tether", "ProgramMenuFolder", "Tether", component, f"[#{program}]", None,
        "View and control your other device", None, None, None, None, "TETHERDIR",
    )])
    # Stops it when files are replaced or removed. `msi add` starts it again.
    msilib.add_data(db, "ServiceControl", [("Tether", "Tether", 2 + 32, None, 1, component)])
    msilib.add_data(db, "Upgrade", [
        (FAMILY, None, VERSION, None, 512, None, "OLDVERSION"),
        (FAMILY, VERSION, None, None, 2, None, "NEWERVERSION"),
    ])
    msilib.add_data(db, "CustomAction", [
        ("TooOld", FAIL, None, "A newer version of Tether is installed already."),
        ("QuitOld", FOLDER + IGNORE_ERRORS, "TETHERDIR", '"[TETHERDIR]tether.exe" quit'),
        # A copy that was started from another folder.
        ("QuitOther", FILE + LATER + IGNORE_ERRORS, program, "quit"),
        ("Undo", FILE + ROLLBACK + AS_SYSTEM + IGNORE_ERRORS, program, "msi undo"),
        ("AddPrivate", FILE + LATER + AS_SYSTEM, program, "msi add"),
        ("AddPublic", FILE + LATER + AS_SYSTEM, program, "msi add --public"),
        ("Remove", FILE + LATER + AS_SYSTEM + IGNORE_ERRORS, program, "msi remove"),
        ("Open", FILE + NO_WAIT, program, None),
    ])
    msilib.add_data(db, "InstallExecuteSequence", [
        ("TooOld", "NEWERVERSION AND NOT Installed", 210),
        ("QuitOld", f"OLDVERSION OR {REMOVING}", 1390),
        ("Remove", REMOVING_FOR_GOOD, 3450),
        ("QuitOther", FIRST, 4010),
        ("Undo", f"{FIRST} AND NOT OLDVERSION", 5910),
        ("AddPrivate", f'{FIRST} AND NOT PUBLICNETWORKS', 5920),
        ("AddPublic", f'{FIRST} AND PUBLICNETWORKS', 5930),
    ])


def add_dialogs(db, program):
    visible, modal, minimize, progress = 1, 2, 4, 32
    plain, transparent, shield = 3, 0x10000 + 3, 0x800000 + 3
    msilib.add_data(db, "TextStyle", [
        ("Normal", "Segoe UI", 9, None, 0),
        ("Title", "Segoe UI Semibold", 14, None, 0),
    ])
    msilib.add_data(db, "CheckBox", [("PUBLICNETWORKS", "1"), ("OPENTETHER", "1")])

    def dialog(name, title, words, first, height=150, style=visible | modal | minimize):
        box = msilib.Dialog(
            db, name, 50, 50, 340, height, style, "Tether Setup", first, first, first
        )
        box.text("Title", 18, 14, 300, 20, transparent, "{\\Title}" + title)
        box.text("Words", 18, 42, 304, 44, transparent, words)
        return box

    def closing(name, title, words):
        box = dialog(name, title, words, "Close")
        box.pushbutton("Close", 266, 120, 56, 18, plain, "Close", None).event("EndDialog", "Exit")

    box = dialog(
        "StartDlg", f"Install Tether {VERSION}",
        "Tether will be installed in Program Files, with an entry in the Start menu. Windows' "
        "firewall will let your other device reach it on private networks.",
        "Install", 190,
    )
    box.checkbox("Public", 18, 92, 304, 14, plain, "PUBLICNETWORKS",
                 "Also on networks that Windows calls public", "Install")
    box.text("Why", 31, 108, 290, 36, transparent,
             "Windows often marks home Wi-Fi as public, so tick this if your devices do not "
             "find each other. Only paired devices get in.")
    box.pushbutton("Install", 206, 160, 56, 18, shield, "Install", "Cancel") \
        .event("EndDialog", "Return")
    box.pushbutton("Cancel", 266, 160, 56, 18, plain, "Cancel", "Public") \
        .event("EndDialog", "Exit")

    box = dialog(
        "RemoveDlg", "Tether is installed already",
        "Remove it from this device? The paired devices are kept, in case it comes back. The "
        "display driver stays. To remove that too, first do so in Tether, on the page about "
        "this device.",
        "Cancel",
    )
    remove = box.pushbutton("Remove", 206, 120, 56, 18, shield, "Remove", "Cancel")
    remove.event("Remove", "ALL", "1", 1)
    remove.event("EndDialog", "Return", "1", 2)
    box.pushbutton("Cancel", 266, 120, 56, 18, plain, "Cancel", "Remove") \
        .event("EndDialog", "Exit")

    # Not modal, because the work goes on behind it.
    box = msilib.Dialog(db, "ProgressDlg", 50, 50, 340, 110, visible | minimize | progress,
                        "Tether Setup", "Action", "Action", "Action")
    box.text("Title", 18, 14, 300, 20, transparent, "{\\Title}One moment")
    box.text("Action", 18, 42, 304, 14, transparent, "Windows may ask for permission.") \
        .mapping("ActionText", "Text")
    box.control("Bar", "ProgressBar", 18, 64, 304, 10, 65537, None, "Working", None, None) \
        .mapping("SetProgress", "Progress")

    box = dialog("ExitDialog", "Done", "Windows has finished the changes.", "Close")
    tick = box.checkbox("OpenIt", 18, 92, 200, 14, plain, "OPENTETHER", "Open Tether", "Close")
    tick.condition("Hide", "Installed OR REMOVE")
    close = box.pushbutton("Close", 266, 120, 56, 18, plain, "Close", "OpenIt")
    close.event("DoAction", "Open", "OPENTETHER AND NOT Installed AND NOT REMOVE", 1)
    close.event("EndDialog", "Return", "1", 2)
    closing("UserExit", "Nothing was changed", "You can start this again at any time.")
    closing("FatalError", "That did not work", "Everything is as it was before.")

    msilib.add_data(db, "InstallUISequence", [
        ("TooOld", "NEWERVERSION AND NOT Installed", 210),
        ("StartDlg", FIRST, 1230),
        ("RemoveDlg", "Installed AND NOT RESUME AND NOT Preselected", 1250),
        ("ProgressDlg", None, 1280),
    ])


def main():
    missing = [f for f in kit_files() if not (KIT / f).is_file()]
    if missing:
        sys.exit(f"missing in {KIT}: {', '.join(missing)}")
    # Early enough that a failed update brings the old version back.
    msilib.change_sequence(sequence.InstallExecuteSequence, "RemoveExistingProducts", 1510)
    db = msilib.init_database(
        str(OUT), schema, "Tether", msilib.gen_uuid(), VERSION, "Tether"
    )
    msilib.add_tables(db, sequence)
    msilib.add_tables(db, text)
    msilib.add_data(db, "Property", [
        ("UpgradeCode", FAMILY),
        ("ALLUSERS", "1"),
        ("ARPPRODUCTICON", "Tether.ico"),
        ("ARPNOMODIFY", "1"),
        ("ARPNOREPAIR", "1"),
        ("DefaultUIFont", "Normal"),
        ("OPENTETHER", "1"),
        # Replaces files whatever their dates say. They only work together.
        ("REINSTALLMODE", "amus"),
        # `tether quit` closes the windows. Windows need not ask about them as well.
        ("MSIRESTARTMANAGERCONTROL", "Disable"),
        ("SecureCustomProperties", "OLDVERSION;NEWERVERSION;PUBLICNETWORKS"),
    ])
    msilib.add_data(db, "Icon", [("Tether.ico", msilib.Binary(str(icon_file())))])
    ids = add_files(db)
    program, component = ids["tether.exe"]
    add_actions(db, program, component)
    add_dialogs(db, program)
    db.Commit()
    db.Close()
    print(f"Created {OUT}")


main()
