Tether
======

Copy this folder to both machines. Then, on each, either

  double-click tether.exe    to use it from this folder, without installing anything, or
  double-click Install.cmd   to install it for the whole machine. Windows asks once. Starting a
                             newer Install.cmd later updates it. To remove it, use the list of
                             apps in Windows' settings.

There is also an .msi file, which does the same as Install.cmd and needs nothing else. Use one or
the other on a machine, not both.

Without installing, Windows asks about the firewall the first time. Allow it for the kind of network that you use.
Windows marks many home networks as "public", so if in doubt, allow both kinds. Other devices on
the network can then reach Tether, but only paired ones get in.

1. On the PC, choose "This PC" at the top, then "Show a code".
2. On the laptop, choose "Pair a device" and type the code. This is needed only once, and works
   for both directions. A phone with Tether can scan the picture below the code instead.
3. On the laptop's Home page, choose one of these, then "Start":
     Share mouse      one mouse and keyboard for both
     Second monitor   makes the laptop an extra display of the PC
     Control          shows the PC's screen and controls it

Home also lists all paired devices, and when each was last seen:
     Rename       gives a device your own name for it, on this machine only
     Remove       takes it off the list; it then needs a new code to connect
     Replace      is offered when a device pairs under a name that is already in the list
     Disconnect   ends the session of a device that is connected to this one
     Why?         finds out why a device cannot be reached, and says what to try

Closing the window keeps Tether beside the clock, so that the other device can still connect.
Right-click the icon there to quit, or turn this off in Settings.

Second monitor
--------------

The first time, Windows asks on the PC whether to install the display driver (Virtual Display
Driver, signed by SignPath Foundation). After that there are no more questions. "This PC" also
has buttons to remove the monitor and to uninstall the driver. On one PC with an AMD graphics card,
installing it crashed the graphics driver. It is installed in another way since 0.4.11, and whether
that helps is not known yet. So save your work first. All else works without this driver.

The laptop appears to the right of the PC's screens; move it in Windows' display settings. Keep
using the PC's mouse and keyboard. Ctrl+Alt+Shift+Z on the laptop lets its own mouse and keyboard
control the PC too. The monitor goes away when you disconnect, or about ten seconds after a lost
connection.

Sound
-----

While one device controls the other, the other one's sound goes to a virtual speaker and is heard
only on the device you sit at. The usual speaker returns when you leave. This also works on a PC
without speakers. The driver, Steam Streaming Speakers, comes with Steam, so Steam must be
installed on the controlled device. The .msi then installs the speaker; otherwise use "Virtual
speaker" on the page "This PC". As a second monitor, the PC keeps its own speakers.

Copy and paste
--------------

While one device views the other, copy text, pictures, files or folders on either, and paste them
on the other. Files are sent only when you paste. Files that you cut go to the recycle bin of the
machine they came from, once all have arrived. Links to other folders are skipped, and whole drives
cannot be copied. What a password manager marks as private stays
where it is. "Shared clipboard" in Settings turns this off; it needs to be on at both ends.

More, all in Settings or on the page "This PC"
----------------------------------------------

  Gamepads            a controller here also works there. The machine that is controlled needs the
                      driver ViGEmBus, which you install yourself: "Gamepad driver" opens its page.
  Match this screen   the other screen takes this one's size and refresh rate until you leave.
                      With the display driver installed, its own screens may go dark meanwhile.
  Wake                on Home, for a paired device that is off or asleep. It needs a network cable
                      there, and Wake-on-LAN turned on in its BIOS and in Windows.
  View in a browser   lets a device without Tether view this PC in its web browser, after pairing
                      with a code of its own. Off until you turn it on. Use it only on networks
                      that you trust, or over Tailscale.
  Tailscale           if it is installed on both, Tether finds the other device through it.

Before sign-in, lock screen and permission prompts
--------------------------------------------------

Only an installed Tether can show these. Choose "Reach this device before sign-in" on the page
"This PC" of the machine to be reached. It adds a Windows service with full rights, and paired
devices can then control everything there, so turn it on only if you need it. "Remove" on the
same page takes it away again. While it is on, showing a pairing code needs an administrator, and
files that you cut on that machine are only copied.

While viewing, hold Ctrl+Alt+Shift and press
  Z   to give the keyboard and mouse back to this machine, or to take them again
  S   to show the delay, frame rate and more, with two buttons. The mouse then belongs to this
      machine, until you press it again to hide them
  X   to switch between the full screen and a window
  D   to see the next screen of the other machine
  O   to see only the window that is in front there, or everything again
  End or Delete   to press Ctrl+Alt+Del on the other machine, if it can be reached before sign-in
  Q   to pause, and to go on. Meanwhile this machine has its keyboard and mouse, and
      the connection and the second monitor stay
  W   to stop

Known limits
  - Windows ignores the viewer's input while a program with administrator rights is in front,
    unless Tether was started as administrator too.
  - Ctrl+Alt+Del, the sign-in screen and permission prompts can be reached only with "Reach this
    device before sign-in", and never from a browser.
  - The second monitor has only been used briefly.
  - Use the same version of Tether on both machines. Older ones still connect, without what is new.

Measuring
---------

Everything also works from a terminal in this folder. Play a video or drag a window around on the
host, and run on the viewer:

     .\tether view --wait-gpu --seconds 60 --csv result.csv > result.txt

Do this four times: each machine as the host, once by cable and once by Wi-Fi. Name the files
accordingly. The text ends with a summary of delay, losses and freezes.

".\tether help" lists all options.
