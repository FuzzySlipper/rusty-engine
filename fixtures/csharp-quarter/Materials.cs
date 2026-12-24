using Rusty.Engine;

namespace CsharpQuarter;

/// <summary>What the quarter is made of, once for the fire, the blasts, the heat, the ear, the shocks, the splinters and the scales.</summary>
internal static class Materials
{
    // Walls of plaster on laths stand no more than boards. So much falls at once here that dust as thick as of one wall would hide all of it.
    private const float LathPressure = 8_000, BoardPressure = 20_000, WallDust = 0.4f, LittleDust = 0.1f;
    // An evening is short: all of it burns sooner than it would.
    private const float TimberSeconds = 60, ShingleSeconds = 45, StrawSeconds = 50, ClothSeconds = 40, WoodGrows = 4, WoodSkin = 1_700;
    private const uint Char = (uint)Stuff.Char;
    private static readonly Color RedBits = new(0.39f, 0.04f, 0.03f, 1);

    public static MatterTable Table { get; } = Make();

    private static MatterTable Make()
    {
        static FireMatter Quick(Matter wood, float seconds) => wood.Burns with { Seconds = seconds, Grows = WoodGrows, Skin = WoodSkin };
        static Matter Dusty(Matter stuff, float dust) => stuff with { Breaks = stuff.Breaks with { Dust = dust } };
        static Matter Lath() => Matters.Brick with { Breaks = Matters.Brick.Breaks with { Pressure = LathPressure, Dust = WallDust } };
        Matter timber = Dusty(Matters.Timber(Char), LittleDust), boards = Matters.Boards(Char), coal = Matters.Char;
        boards = boards with { Burns = Quick(boards, TimberSeconds), Breaks = boards.Breaks with { Pressure = BoardPressure, Dust = LittleDust } };
        Matter straw = Dusty(Matters.Thatch, LittleDust), cloth = Dusty(Matters.Cloth, LittleDust);
        straw = straw with { Burns = straw.Burns with { Seconds = StrawSeconds } };
        cloth = cloth with { Burns = cloth.Burns with { Seconds = ClothSeconds } };
        Matter cobble = Matters.Stone with { Breaks = default, Weighs = Matters.Stone.Breaks.Density };
        return new()
        {
            [(uint)Stuff.Earth] = Matters.Earth,
            [(uint)Stuff.Cobble] = cobble,
            [(uint)Stuff.Stone] = Dusty(Matters.Stone, WallDust),
            [(uint)Stuff.Brick] = Dusty(Matters.Brick, WallDust),
            [(uint)Stuff.Plaster] = Lath(),
            [(uint)Stuff.Ochre] = Lath(),
            [(uint)Stuff.Rose] = Lath(),
            [(uint)Stuff.Timber] = timber with { Burns = Quick(timber, TimberSeconds) },
            [(uint)Stuff.Boards] = boards,
            [(uint)Stuff.Shingle] = boards with { Burns = Quick(boards, ShingleSeconds) },
            [(uint)Stuff.Thatch] = straw,
            [(uint)Stuff.Straw] = straw,
            [(uint)Stuff.Cloth] = cloth,
            [(uint)Stuff.Red] = cloth with { Splinters = cloth.Splinters with { Colour = RedBits } },
            [Char] = Dusty(coal, LittleDust) with { Burns = Quick(coal, TimberSeconds) },
            [(uint)Stuff.Glass] = Dusty(Matters.Glass, 0),
            [(uint)Stuff.Iron] = Matters.Iron,
            [(uint)Stuff.Oil] = Matters.Oil,
        };
    }
}
