Tether
======

Copy this folder to both machines. Open a terminal in it.

1. On the machine to be seen:

     .\tether host

   Windows asks about the firewall the first time. Allow it for the kind of network that you
   use. Windows marks many home networks as "public", so if in doubt, allow both kinds. Other
   devices on the network can then reach Tether, but only paired ones get in.
   A six-digit PIN appears. Leave this window open.

2. On the machine you sit at, once:

     .\tether pair 123456

   Use the PIN from step 1. If the machine is not found, add its IP address after the PIN.

3. Then, whenever you like:

     .\tether view

   Over Tailscale, add the other machine's address: .\tether view 100.x.y.z

To go the other way, repeat the steps with the machines swapped, except the pairing: one is enough
for both directions.

Second monitor
--------------

To use the laptop as an extra monitor of the PC, start ".\tether host" on the PC and run this on
the laptop:

     .\tether view --second-monitor

The first time, Windows asks on the PC whether to install the display driver (Virtual Display
Driver, signed by SignPath Foundation). After that there are no more questions.

The laptop appears to the right of the PC's screens; move it in Windows' display settings. Keep
using the PC's mouse and keyboard. Ctrl+Alt+Shift+Z on the laptop lets its own mouse and keyboard
control the PC too.

The monitor goes away when you quit the viewer, about ten seconds after a lost connection, or
when you run this on the PC:

     .\tether display remove

".\tether display uninstall" removes the driver as well.


While viewing, hold Ctrl+Alt+Shift and press
  Z   to give the keyboard and mouse back to this machine, or to take them again
  X   to switch between the full screen and a window
  Q   to quit

Known limits
  - Windows ignores the viewer's input while a program with administrator rights is in front,
    unless "tether host" was started as administrator too.
  - Ctrl+Alt+Del, the sign-in screen and permission prompts cannot be reached yet.
  - The host keeps playing its sound aloud as well.


Measuring (this is what the project needs next)
-----------------------------------------------

Play a video or drag a window around on the host, and run on the viewer:

     .\tether view --wait-gpu --seconds 60 --csv result.csv > result.txt

Do this four times: each machine as the host, once by cable and once by Wi-Fi. Name the files
accordingly. The text ends with a summary of delay, losses and freezes.

".\tether help" lists all options.
