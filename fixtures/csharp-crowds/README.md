# C# crowds

Hundreds of people in one small town with [`engine.Crowd`](../../docs/crowds.md): a
market where an ox draws a wagon past the stalls, a jam at a hall's only door, a bull
that tears loose on the terrace, where those who flee drop off the edge and it has to go
round by the stairs, and a company that marches through all of them.

```sh
rusty demo crowds
```

| Key | Does |
| --- | --- |
| 1 to 4 | market, door, panic, company |
| C | twice as many people, up to 1,600 |
| O, L | opens and shuts the hall's side door and front door |
| H | halts the company, or marches on |
| F | on foot among them, or flying |
| WASD, Shift, mouse | move, faster, look |

`Scenes.cs` is all a product has to do: who is there, what they are after, who is
afraid until when, where the captain leads. `Town.cs` builds the place of boxes that
are drawn, collided with and what the navigation grid is derived from, and lays a solid
area where a shut door stands. `Figures.cs` draws everybody as a skinned mesh and picks
the clip and its speed from how the body goes.

Live-debug commands: `crowds.scene <name> <people>`, `crowds.door <front|side> <open>`,
`crowds.halt <true|false>`, `crowds.view <name>`, `crowds.eye <x y z> <x y z>`,
`crowds.foot <true|false>`, `crowds.draw <true|false>` and
`crowds.focus <true|false>` to tell costs apart, and the read-only `crowds.inspect`
and `crowds.where`.

`generate-people.py` makes the figures and clips from those of the
[townsfolk](../csharp-townsfolk/README.md). The houses, stalls and textures are the
[city's](../csharp-city/README.md).
