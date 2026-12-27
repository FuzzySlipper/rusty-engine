# C# weather fronts

A plain, a ridge across the wind and a valley in its lee, 80 km of them, under the
[weather the game's fronts bring](../../docs/weather-fronts.md). Every day a belt of rain comes over from the
west. Watch it darken the climb, thin out behind the ridge and leave one side wet, and be up at dawn for the fog
in the valleys. The panel says what the weather is where the camera is, and when it will rain in the two villages.

```sh
rusty demo weather-fronts
```

| Key | Does |
| --- | --- |
| WASD, Shift, mouse | fly, faster, look |
| 1 to 6 | from the plain before the ridge, on its crest, behind it, over the lee valley, high up, in Leeford's street |
| T | how fast the hours go: not at all, as they do, 0.02, 0.05 and 0.2 a second |
| J, K | an hour on, an hour back |
| N | the next dawn |
| G | the valleys' fog |
| L | the hills, or a flat sea in their place, for the weather alone |
| M | draw the weather, or the scene's own clear sky |

The Engine works the weather out and draws it. The demo gives it the fronts (`Fronts.cs`) and the land
(`Land.ForWeather`), lights the hour, and lets the rain about the camera fall as hard as `Weather.Ask` says it
does there (`Sky.cs`). Lightning strikes in the belt every few seconds, a
[light within the clouds](../../docs/skies.md#lights-within-the-clouds) for a quarter of one (`Lightning.cs`).

Live-debug commands: `fronts.view <front|crest|lee|valley|high|street>`,
`fronts.look <x> <z> <above> <bearing> <pitch>`, `fronts.hour <hours>`, `fronts.rate <0-4>`, `fronts.fog <strength>`,
`fronts.hills <bool>`, `fronts.drawn <bool>`, `fronts.strike <x> <z>` and the read-only `fronts.inspect`.
