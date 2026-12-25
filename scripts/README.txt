Tether
======

Copy this folder to both machines and double-click tether.exe on each.

Windows asks about the firewall the first time. Allow it for the kind of network that you use.
Windows marks many home networks as "public", so if in doubt, allow both kinds. Other devices on
the network can then reach Tether, but only paired ones get in.

1. On the PC, choose "This PC" at the top, then "Show a code".
2. On the laptop, choose "Pair a device" and type the code. This is needed only once, and works
   for both directions.
3. On the laptop's Home page:
     Extend to this laptop   makes the laptop a second monitor of the PC
     Control ...             shows the PC's screen and controls it

Closing the window keeps Tether beside the clock, so that the other device can still connect.
Right-click the icon there to quit, or turn this off in Settings.

Second monitor
--------------

The first time, Windows asks on the PC whether to install the display driver (Virtual Display
Driver, signed by SignPath Foundation). After that there are no more questions. "This PC" also
has buttons to remove the monitor and to uninstall the driver.

The laptop appears to the right of the PC's screens; move it in Windows' display settings. Keep
using the PC's mouse and keyboard. Ctrl+Alt+Shift+Z on the laptop lets its own mouse and keyboard
control the PC too. The monitor goes away when you disconnect, or about ten seconds after a lost
connection.


While viewing, hold Ctrl+Alt+Shift and press
  Z   to give the keyboard and mouse back to this machine, or to take them again
  S   to show the delay, frame rate and more, with two buttons. The mouse then belongs to this
      machine, until you press it again to hide them
  X   to switch between the full screen and a window
  Q   to quit

Known limits
  - Windows ignores the viewer's input while a program with administrator rights is in front,
    unless Tether was started as administrator too.
  - Ctrl+Alt+Del, the sign-in screen and permission prompts cannot be reached yet.
  - The second monitor has not been tried with the real driver yet.
  - The host keeps playing its sound aloud as well.


Measuring (this is what the project needs next)
-----------------------------------------------

Everything also works from a terminal in this folder. Play a video or drag a window around on the
host, and run on the viewer:

     .\tether view --wait-gpu --seconds 60 --csv result.csv > result.txt

Do this four times: each machine as the host, once by cable and once by Wi-Fi. Name the files
accordingly. The text ends with a summary of delay, losses and freezes.

".\tether help" lists all options.
