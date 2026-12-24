using System.Numerics;
using CsharpVoyage;
using Rusty.Engine;

namespace CsharpWeatherFronts;

/// <summary>A few dozen houses about a church, to see the weather's size by.</summary>
internal sealed class Village
{
    private const uint Wall = 0, Roof = 1;
    private const int Houses = 46;
    private const float Turn = 2.4f, Spread = 27;

    private readonly AppearanceFact fact;

    internal Village(IEngineContext engine, Material[] materials, ulong id, Vector2 at)
    {
        Shapes shape = new();
        Vector3 foot = Land.On(at, 0);
        for (int house = 0; house < Houses; house++)
        {
            float way = house * Turn, off = Spread * MathF.Sqrt(house + 1.5f) + (house == 0 ? 0 : 8);
            Vector2 place = new(MathF.Cos(way) * off, MathF.Sin(way) * off);
            float ground = Land.Height(at.X + place.X, at.Y + place.Y) - foot.Y;
            House(shape, new(place.X, ground, place.Y), house * 1.3f, new(4.2f, 2.8f, 6 + house % 3 * 1.5f));
        }
        House(shape, Vector3.Zero, 0.3f, new(6, 5, 13));
        shape.Box(Wall, new(0, 9, 17), new(3, 10, 3));
        shape.Post(Roof, new(0, 19, 17), 13, 4.4f, 0.1f, 4);
        Appearance look = engine.Graphics.CreateMeshAppearance(engine.Graphics.CreateMeshResource(shape.Mesh(materials)));
        fact = new(id, false, 0, new(foot, Quaternion.Identity, Vector3.One), look, true, RenderLayer.Scene, ShadowCasting.Cast);
    }

    internal AppearanceFact Fact => fact;

    internal static Material[] Paint(IEngineContext engine)
    {
        Color white = new(1, 1, 1, 1);
        Material Of(float r, float g, float b) => engine.Graphics.CreateMaterial(new(Color.FromSrgb(r, g, b), default, 0.85f, white, Vector3.Zero, 0, false));
        return [Of(0.82f, 0.78f, 0.70f), Of(0.48f, 0.24f, 0.18f)];
    }

    private static void House(Shapes shape, Vector3 foot, float yaw, Vector3 half)
    {
        Quaternion turn = Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw);
        Vector3 At(float x, float y, float z) => foot + Vector3.Transform(new Vector3(x, y, z), turn);
        shape.Box(Wall, foot + Vector3.UnitY * half.Y, half + Vector3.UnitY * 0.5f, turn);
        float eaves = 2 * half.Y, ridge = eaves + half.X, x = half.X + 0.5f, z = half.Z + 0.5f;
        shape.Face(Roof, At(-x, eaves, z), At(0, ridge, z), At(0, ridge, -z), At(-x, eaves, -z));
        shape.Face(Roof, At(x, eaves, -z), At(0, ridge, -z), At(0, ridge, z), At(x, eaves, z));
        shape.Face(Wall, At(-x, eaves, z), At(x, eaves, z), At(0, ridge, z), At(0, ridge, z));
        shape.Face(Wall, At(x, eaves, -z), At(-x, eaves, -z), At(0, ridge, -z), At(0, ridge, -z));
    }
}
