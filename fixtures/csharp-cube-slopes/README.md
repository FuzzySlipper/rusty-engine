# Slopes on small cubes

A trial: a kennel, a chest, a barrel and a chair of small cubes as plain cubes, as the smooth
surfaces there are, and with the slopes their author chose (`"slope"` in the legend of
[models/slopes.json](models/slopes.json)), side by side.

Pack the models with this tree's `rusty`, as their states hold the slopes:

```
rusty asset cube-objects models/slopes.json --output content/objects
```

Live-debug commands: `slopes.compare chair DualContouring`, `slopes.only kennel Slopes 0.6`,
`slopes.many Slopes 24 24 1.5`, `slopes.view`, `slopes.shoot`, `slopes.relief true`.
