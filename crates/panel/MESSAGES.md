# What the PC tells the phone

JSON, each message behind its length (4 bytes, big endian). Requests: `Request` in `src/message.rs`.
Every state is one object with its topic as the only key, sent when it changes. `null` as a value
means "unknown": the phone leaves it out and never shows a zero. A whole topic can be
`null` (nothing there) or `{"off":true}` (the user forbade it on the PC). Unknown keys are ignored.
Sizes are bytes, times are milliseconds, points in time are seconds since 1970, percentages 0 to 100.

```jsonc
{"stats":{"cpu":34,"gpu":71,"gpu_temp":62,          // gpu: the busiest card; temperature in °C
  "memory":{"used":1,"total":2},
  "disk":{"busy":3,"used":1,"total":2},             // the disk that Windows is on
  "network":{"down":4200000,"up":300000}}}          // bytes per second
{"media":{"player":"id","players":[{"id":"id","name":"Apple Music"}],
  "title":"","artist":"","album":"","playing":true,
  "position":96000,"length":214000,                 // position: when sent; it goes on by itself while playing
  "can_seek":true,"can_next":true,"can_previous":true,
  "picture":"media:1a2b"}}                          // or null; a new name for a new picture
{"volume":{"output":{"percent":64,"muted":false},   // or null
  "apps":[{"id":"","name":"Discord","percent":80,"muted":false}],
  "microphone":{"muted":false}}}                    // or null
{"keys":{"keys":[{"id":"","name":"Editor","icon":"code"}],
  "lock":true,"power":false}}                       // which of the two groups the PC allows
{"games":[{"id":"steam:570","name":"","store":"Steam","picture":"games:steam:570"}]}  // or picture null
{"ai":{"claude":{"limits":[{"name":"5 hours","percent":62,"resets":1767000000}],
    "read":1767000000,"note":null},                 // when the limits were read; note: why there are none
  "codex":{"limits":[],"read":null,"note":"…"},     // either may be null: not installed
  "sessions":[{"name":"Tether","tool":"Claude","state":"working"}]}}  // working, waiting, done
{"discord":{"state":"ready","note":null,            // setup, closed, asking, ready
  "muted":false,"deafened":false,
  "channel":{"id":"","name":"","server":"",         // or null
    "people":[{"id":"","name":"","speaking":false,"muted":false,"me":false}]},
  "channels":[{"id":"","name":"","server":"","people":2}]}}
{"failed":"words for the user"}
{"picture":{"name":"games:steam:570","data":"base64, or null"}}
```
