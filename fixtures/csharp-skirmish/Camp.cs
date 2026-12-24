using System.Numerics;
using Rusty.Engine;

namespace CsharpSkirmish;

/// <summary>Behind the line: a place for each of the common effects, with what causes it.</summary>
internal sealed class Camp : IDisposable
{
    internal static readonly Vector2 Centre = new(-6, 52);
    internal static readonly Vector3 Forge = Land.Point(-6, 54), Wall = Land.Point(12, 52), Trough = Land.Point(4, 46);
    internal static readonly Vector3 Oak = Land.Point(Land.LoneOak.X, Land.LoneOak.Z);
    private static readonly Vector3 Anvil = Forge + new Vector3(0.9f, 0.86f, 0.2f), Fire = Forge + new Vector3(-1.1f, 0.95f, -0.3f);
    private const float StrikeSeconds = 0.85f, ShotSeconds = 1.7f, StoneSeconds = 2.4f;
    private const float RideRadius = 12, RideSpeed = 9, StrideMetres = 1.6f, RunMetres = 0.95f;
    private const ulong RiderOffset = 20;
    internal static readonly Vector2 RideCentre = new(-32, 26);

    private readonly IEngineContext engine;
    private readonly Look look;
    private readonly ulong firstId;
    private readonly Light forgeLight, strikeLight;
    private readonly PresentationEmitter embers, motes, leaves, trail;
    private readonly Appearance[] horses;
    /// <summary>Where the horse is.</summary>
    internal Vector3 Rider { get; private set; }

    private double time;
    private float struck = 1;
    private ulong seed = 5_000_000;

    internal Camp(IEngineContext engine, Look look, ulong firstId, ulong firstLight, ulong firstEmitter)
    {
        (this.engine, this.look, this.firstId) = (engine, look, firstId);
        look.Put(firstId, look.Of(Smithy()), Forge);
        look.Put(firstId + 1, look.Man(Stuff.White, Pose.Stands), Forge + new Vector3(0.9f, 0, 1.0f));
        look.Put(firstId + 2, look.Of(new Shapes().Box(Stuff.Stone, new(0, 0.9f, 0), new(5, 1.8f, 0.45f)).Box(Stuff.Stone, new(0, 1.86f, 0), new(5.1f, 0.14f, 0.6f))), Wall);
        look.Put(firstId + 3, look.Of(new Shapes().Box(Stuff.Wood, new(0, 0.33f, 0.52f), new(3, 0.66f, 0.08f)).Box(Stuff.Wood, new(0, 0.33f, -0.52f), new(3, 0.66f, 0.08f))
            .Box(Stuff.Wood, new(1.5f, 0.33f, 0), new(0.08f, 0.66f, 1.12f)).Box(Stuff.Wood, new(-1.5f, 0.33f, 0), new(0.08f, 0.66f, 1.12f))
            .Box(Stuff.Water, new(0, 0.29f, 0), new(2.92f, 0.58f, 0.96f))), Trough);
        horses = [look.Of(OnHorse(false)), look.Of(OnHorse(true))];
        forgeLight = engine.Graphics.CreateLight(Lamp(FirstLightOf(firstLight, 0), Fire + Vector3.UnitY * 0.25f, new(1, 0.42f, 0.13f), 3, 9));
        strikeLight = engine.Graphics.CreateLight(Lamp(FirstLightOf(firstLight, 1), Anvil + Vector3.UnitY * 0.2f, new(1, 0.7f, 0.35f), 0, 6));
        lights = firstLight;

        embers = engine.Presentation.CreateEmitter(ParticleEffects.Embers(Fire, 11, 0.6f, 40) with { LogicalId = firstEmitter });
        motes = engine.Presentation.CreateEmitter(ParticleEffects.Motes(Forge + Vector3.UnitY * 1.3f, new(2.4f, 1.2f, 1.9f), 12, 90) with { LogicalId = firstEmitter + 1 });
        leaves = engine.Presentation.CreateEmitter(ParticleEffects.Leaves(Oak + Vector3.UnitY * 7.5f, new(4.5f, 2, 4.5f), 13, 45) with { LogicalId = firstEmitter + 2 });
        trail = engine.Presentation.CreateEmitter(ParticleEffects.Trail(new PresentationAnchor(PresentationAnchorKind.EntityAttached, default, firstId + RiderOffset, new(0, 0.1f, 1)), 14, 0.9f, 70)
            with { LogicalId = firstEmitter + 3 });
    }

    private readonly ulong lights;

    private static ulong FirstLightOf(ulong first, ulong index) => first + index;

    internal void Step(float seconds)
    {
        double before = time;
        time += seconds;
        bool Every(float period, float offset = 0) => Math.Floor((time - offset) / period) > Math.Floor((before - offset) / period);
        struck += seconds;
        if (Every(StrikeSeconds))
        {
            engine.Presentation.EmitParticles(ParticleEffects.Sparks(Anvil, new Vector3(0.3f, 0.55f, -0.6f), ++seed, 110, 6));
            struck = 0;
        }
        engine.Graphics.UpdateLight(new(forgeLight, Lamp(lights, Fire + Vector3.UnitY * 0.25f, new(1, 0.42f, 0.13f), 3 * (0.75f + 0.5f * Land.Noise(time * 7, 0)), 9)));
        engine.Graphics.UpdateLight(new(strikeLight, Lamp(lights + 1, Anvil + Vector3.UnitY * 0.2f, new(1, 0.7f, 0.35f), 5 * MathF.Exp(-struck * 14), 6)));
        if (Every(ShotSeconds, 0.4f))
        {
            Vector3 hit = Wall + new Vector3(4 * (Land.Unit((long)seed, 1, 51) - 0.5f), 0.5f + 1.1f * Land.Unit((long)seed, 2, 51), 0.23f);
            Color mortar = new(0.55f, 0.51f, 0.45f, 1);
            engine.Presentation.EmitParticles(ParticleEffects.Impact(hit, Vector3.UnitZ, ++seed, 0.45f, mortar));
            engine.Presentation.EmitParticles(ParticleEffects.Chips(hit, Vector3.UnitZ, ++seed, 0.025f, 26, mortar));
        }
        if (Every(StoneSeconds, 0.9f))
            engine.Presentation.EmitParticles(ParticleEffects.Splash(Trough + new Vector3(2 * (Land.Unit((long)seed, 3, 51) - 0.5f), 0.6f, 0), ++seed, 0.55f));
        Ride();
    }

    /// <summary>Somebody on a horse, round and round.</summary>
    private void Ride()
    {
        double way = time * RideSpeed;
        float angle = (float)(way / RideRadius % (2 * Math.PI)), stride = (float)(way / StrideMetres % 2);
        (float sin, float cos) = MathF.SinCos(angle);
        Vector3 at = Land.Point(RideCentre.X + RideRadius * cos, RideCentre.Y + RideRadius * sin, 0.08f * MathF.Abs(MathF.Sin(stride * MathF.PI)));
        // Facing where it goes: along (−sin, cos), and −z is ahead.
        Rider = at;
        look.Put(firstId + RiderOffset, horses[stride < 1 ? 0 : 1], at, MathF.Atan2(sin, -cos));
    }

    /// <summary>A runner's step from <paramref name="before"/> to <paramref name="now"/>, metres along the way.</summary>
    internal static bool Steps(double before, double now) => Math.Floor(now / RunMetres) > Math.Floor(before / RunMetres);

    private static LightRequest Lamp(ulong id, Vector3 at, Vector3 colour, float strength, float reach) => new(id, false, 0,
        new LightDescriptor(LightKind.Point, colour, strength, strength > 0.01f, at, Vector3.UnitY, true, reach, 2, 0, 0, LightShadowIntent.Disabled));

    /// <summary>A roof on posts over a forge and an anvil, planked at the back with the sun coming between.</summary>
    private static Shapes Smithy()
    {
        Shapes smithy = new();
        foreach (float x in (float[])[-2.6f, 2.6f])
        foreach (float z in (float[])[-2, 2]) smithy.Box(Stuff.Wood, new(x, 1.3f, z), new(0.16f, 2.6f, 0.16f));
        for (int plank = 0; plank < 17; plank++)
            if (plank % 5 != 3) smithy.Box(Stuff.Wood, new(-2.5f + plank * 0.312f, 1.25f, 2.05f), new(0.27f, 2.5f, 0.04f));
        for (int plank = 0; plank < 9; plank++)
            smithy.Box(Stuff.Wood, new(0, 2.72f + 0.05f * plank, -2.1f + plank * 0.53f), new(5.9f, 0.05f, 0.56f), Quaternion.CreateFromAxisAngle(Vector3.UnitX, -0.094f));
        smithy.Box(Stuff.Stone, new(-1.1f, 0.42f, -0.3f), new(1.2f, 0.84f, 1)).Box(Stuff.Coal, new(-1.1f, 0.87f, -0.3f), new(0.85f, 0.09f, 0.65f));
        smithy.Limb(Stuff.Wood, 12, (new(0.9f, 0, 0.2f), 0.24f), (new(0.9f, 0.55f, 0.2f), 0.22f));
        return smithy.Box(Stuff.Black, new(0.9f, 0.62f, 0.2f), new(0.2f, 0.14f, 0.3f)).Box(Stuff.Steel, new(0.9f, 0.77f, 0.2f), new(0.2f, 0.16f, 0.62f));
    }

    /// <summary>A horse at a gallop and who rides it, facing −z, in the first or the second half of its stride.</summary>
    private static Shapes OnHorse(bool gathered)
    {
        Shapes horse = new Shapes()
            .Limb(Stuff.Horse, 12, (new(0, 1.2f, 0.78f), 0.12f), (new(0, 1.22f, 0.62f), 0.27f), (new(0, 1.16f, 0.1f), 0.27f), (new(0, 1.2f, -0.45f), 0.28f), (new(0, 1.28f, -0.68f), 0.17f))
            .Limb(Stuff.Horse, 10, (new(0, 1.3f, -0.55f), 0.2f), (new(0, 1.62f, -0.95f), 0.13f), (new(0, 1.78f, -1.12f), 0.1f))
            .Limb(Stuff.Horse, 10, (new(0, 1.84f, -1.05f), 0.1f), (new(0, 1.72f, -1.3f), 0.085f), (new(0, 1.58f, -1.52f), 0.055f))
            .Limb(Stuff.Black, 6, (new(0, 1.3f, 0.8f), 0.05f), (new(0, 1.2f, 1.1f), 0.07f), (new(0, 0.85f, 1.3f), 0.03f));
        foreach (float side in (float[])[-1, 1])
        {
            float reach = (gathered ? -0.35f : 0.55f) + 0.12f * side;
            horse.Limb(Stuff.Horse, 8, (new(0.14f * side, 1.1f, -0.48f), 0.11f), (new(0.14f * side, 0.68f, -0.48f - reach * 0.7f), 0.055f), (new(0.14f * side, 0.2f, -0.48f - reach), 0.035f), (new(0.14f * side, 0.1f, -0.5f - reach), 0.05f));
            horse.Limb(Stuff.Horse, 8, (new(0.14f * side, 1.12f, 0.58f), 0.14f), (new(0.14f * side, 0.66f, 0.62f + reach * 0.6f), 0.06f), (new(0.14f * side, 0.2f, 0.58f + reach), 0.037f), (new(0.14f * side, 0.1f, 0.56f + reach), 0.05f));
            horse.Limb(Stuff.White, 8, (new(0.15f * side, 1.42f, 0.05f), 0.1f), (new(0.33f * side, 1.1f, -0.18f), 0.075f), (new(0.33f * side, 0.72f, 0), 0.05f));
            horse.Limb(Stuff.Blue, 8, (new(0.18f * side, 1.95f, -0.03f), 0.065f), (new(0.24f * side, 1.68f, -0.05f), 0.05f), (new(0.08f * side, 1.58f, -0.34f), 0.04f));
        }
        return horse.Limb(Stuff.Blue, 12, (new(0, 1.4f, 0.08f), 0.18f), (new(0, 1.62f, 0.04f), 0.15f), (new(0, 1.92f, -0.02f), 0.17f), (new(0, 2.04f, -0.04f), 0.07f))
            .Ball(Stuff.Skin, new(0, 2.18f, -0.06f), 0.1f, 1.15f).Limb(Stuff.Black, 12, (new(0, 2.22f, -0.05f), 0.115f), (new(0, 2.38f, -0.04f), 0.12f));
    }

    public void Dispose()
    {
        foreach (PresentationEmitter emitter in (PresentationEmitter[])[embers, motes, leaves, trail]) emitter.Dispose();
        forgeLight.Dispose();
        strikeLight.Dispose();
    }
}
