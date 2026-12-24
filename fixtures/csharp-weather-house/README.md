# C# weather house

A cottage of two rooms on a lawn, in the [weather outside it](../../docs/voxel-places.md#the-weather-outside).
A hearth burns under a chimney, there is a door at each end and a window without glass, and the roof can be shot
open over a sunken bath. The wall towards the viewer is glass that is not drawn.

```sh
rusty demo weather-house
```

| Key | Does |
| --- | --- |
| WASD, Shift, mouse | fly, faster, look |
| left button | shoot a hole into the roof or a wall |
| V, T | the wind: none, 5 m/s, 10 m/s; and turn it by 45° |
| P | a cloudburst of 300 mm an hour, for a puddle within a minute |
| N | a cold night: 20 K colder outside than in |
| F | the hearth |
| E, B | the front and the back door |
| G | fill both rooms with smoke |
| M | mend every hole |
| 1 to 4 | from the lawn, before the rooms, from downwind, under the roof |
| H | the show: the hearth, a breeze, a house full of smoke aired by both doors, then the roof and the rain |
| R | start over |

The Engine lets the wind through the house, carries the smoke in the place's box
and lets the rain in (`House.cs`). What leaves the box is the product's to show:
`Look.Drift` lets puffs go with the wind from where `Smoke.ReadLeaving` says
smoke does. The rain that is seen is the camera's, and falls as hard as the place
is told.

Live-debug commands: `weather.play`, `weather.reset`,
`weather.view <wide|rooms|lee|roof>`, `weather.wind <m/s> <degrees>`,
`weather.cold <kelvin>`, `weather.rain <mm/h>`, `weather.fire <bool>`,
`weather.door <front|back> <bool>`, `weather.fill <grams>`, `weather.breach`,
`weather.mend` and the read-only `weather.inspect`.
