using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Application;
using Rusty.Engine.Debugging;
using Rusty.Engine.Input;

namespace CsharpRockfall;

/// <summary>A cliff with a smooth surface to blow boulders out of, which keep that surface, fall, break and lie down.</summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const double FieldOfView = 60, Near = 0.1, Far = 400;
    private const ulong SunId = 1, SkyLightId = 2;
    private const float SunIntensity = 3.4f, SunReach = 45, SkyIntensity = 0.95f, FlySpeed = 6, FastSpeed = 18;
    private const float BlastRadius = 1.9f, BoulderSize = 1.15f;
    private static readonly Vector3 SunTravel = Vector3.Normalize(new(-0.55f, -0.75f, -0.5f)), SunColour = new(1, 0.92f, 0.8f);
    private static readonly Vector3 Above = new(0.55f, 0.68f, 0.9f), Below = new(0.36f, 0.33f, 0.27f);
    private static readonly Dictionary<string, (Vector3 Eye, Vector3 Target)> Views = new()
    {
        ["wide"] = (new(9, 5.5f, 15.5f), new(0, 4.4f, 1)),
        ["foot"] = (new(-7, 1.9f, 10), new(0.5f, 2.6f, 2.5f)),
        ["hole"] = (new(1.5f, 6.5f, 9), new(-3, 5.5f, 1)),
    };

    /// <summary>What happens in the show, by the second it happens at.</summary>
    private static readonly (double At, Func<Rockfall, string> Do)[] Show =
    [
        (1.0, fall => fall.Blast(new(-3.4f, 5.6f, 2.6f), 1.9f, BoulderSize)),
        (4.0, fall => fall.Slab(new(3.2f, 8.2f, 2.6f), new(2.1f, 2.4f, 1.5f))),
        (6.6, fall => fall.CrackLargest()),
        (7.4, fall => fall.CrackLargest()),
        (9.0, fall => fall.Blast(new(0.2f, 9.6f, 2.4f), 2.1f, BoulderSize)),
        (12.0, fall => fall.CrackLargest()),
        (17.0, fall => fall.Settle()),
    ];

    private readonly IEngineContext engine;
    private readonly Rock rock;
    private readonly RenderResource sky;
    private readonly Light sun, skyLight;
    private readonly Camera camera;
    private readonly FpsInput input = new(FpsInputConfig.Standard);

    private Rockfall fall;
    private Vector3 eye;
    private LookState aim;
    private double showAt = -1;
    private string last = "none";

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        rock = new(engine);
        sky = engine.Graphics.OpenResource(new("day.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle;
        engine.CameraView.SetSkyBackground(sky);
        engine.CameraView.SetToneMapping(new(ToneMappingOperator.AcesFilmic, 1));
        sun = engine.Graphics.CreateLight(new(SunId, false, 0, new LightDescriptor(LightKind.Directional, SunColour, SunIntensity, true,
            Vector3.Zero, SunTravel, true, SunReach, 0, 0, 0, LightShadowIntent.Requested)));
        skyLight = engine.Graphics.CreateLight(new(SkyLightId, false, 0, LightDescriptor.Hemisphere(Above, Below, SkyIntensity)));
        fall = new(engine, rock);
        camera = engine.CameraView.CreateCamera(Camera());
        engine.CameraView.SetActiveCamera(camera);
        View("wide");
    }

    public ProductUpdateResult Update(ProductUpdate update)
    {
        FpsInputFrame frame = input.Consume(update.Input, (float)update.Facts.HostElapsedSeconds);
        LookReceipt looked = input.IntegrateLook(aim, frame);
        aim = looked.After;
        PhysicalInputState keys = input.Physical;
        if (keys.Pressed(PointerButton.Primary)) Fire();
        if (keys.Pressed(PointerButton.Secondary)) Blast();
        if (keys.Pressed(KeyboardControl.KeyH)) Play();
        if (keys.Pressed(KeyboardControl.KeyT)) Settle();
        if (keys.Pressed(KeyboardControl.KeyR)) Reset();
        fall.Follow();
        for (uint step = 0; step < update.Facts.AdmittedStepCount; step++)
        {
            float seconds = (float)update.Facts.FixedDeltaSeconds;
            float speed = keys.Held(KeyboardControl.ShiftLeft) ? FastSpeed : FlySpeed;
            eye += (Forward * frame.Movement.Y + Right * frame.Movement.X) * speed * seconds;
            Cue(seconds);
            fall.Step(seconds);
        }
        engine.CameraView.UpdateCamera(new(camera, Camera()));
        return ProductUpdateResult.None;
    }

    public void Start() { }
    public void Pause() => input.Physical.Clear();
    public void Resume() { }
    public void Restart() { }
    public void Shutdown() { }

    public void Dispose()
    {
        fall.Dispose();
        engine.CameraView.ClearSkyBackground(default);
        camera.Dispose();
        sun.Dispose();
        skyLight.Dispose();
        rock.Dispose();
        sky.Dispose();
    }

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);

    [DebugCommand("rockfall.play", Description = "Puts the cliff back and plays the show: two blasts and a slab, cracked as they fall, then settled.")]
    public string Play()
    {
        Reset();
        showAt = 0;
        return View("wide");
    }

    [DebugCommand("rockfall.reset", Description = "Puts the cliff back whole.")]
    public string Reset()
    {
        fall.Dispose();
        fall = new(engine, rock);
        showAt = -1;
        return "reset";
    }

    [DebugCommand("rockfall.view", Description = "Looks from a fixed place: wide, foot or hole.")]
    public string View(string name)
    {
        if (!Views.TryGetValue(name, out (Vector3 Eye, Vector3 Target) view)) return $"no view {name}";
        return Place(view.Eye.X, view.Eye.Y, view.Eye.Z, view.Target.X, view.Target.Y, view.Target.Z);
    }

    [DebugCommand("rockfall.place", Description = "Puts the eye at x y z metres, looking at x y z.")]
    public string Place(float x, float y, float z, float targetX, float targetY, float targetZ)
    {
        eye = new(x, y, z);
        Vector3 along = new Vector3(targetX, targetY, targetZ) - eye;
        aim = new(MathF.Atan2(along.X, -along.Z), MathF.Atan2(along.Y, new Vector2(along.X, along.Z).Length()));
        return $"eye {eye}";
    }

    [DebugCommand("rockfall.fire", Description = "Fires where the eye looks: cracks a boulder, or bites the cliff.")]
    public string Fire() => last = fall.Shoot(eye, Forward);

    [DebugCommand("rockfall.blast", Description = "Blasts boulders out of the cliff where the eye looks.")]
    public string Blast()
    {
        SpatialHit hit = engine.Spatial.PickVoxel(new(fall.Session, eye, Forward, Far));
        return last = hit.Present ? fall.Blast(eye + Forward * ((float)hit.Distance + BlastRadius / 2), BlastRadius, BoulderSize) : "nothing";
    }

    [DebugCommand("rockfall.break", Description = "Breaks the rock within a radius of x y z into boulders of about this size, in metres.")]
    public string Break(float x, float y, float z, float radius, float size) => last = fall.Blast(new(x, y, z), radius, size);

    [DebugCommand("rockfall.settle", Description = "Makes every boulder at rest part of the ground.")]
    public string Settle() => last = fall.Settle();

    [DebugCommand("rockfall.inspect", Description = "Read-only: the boulders, how they are drawn, and what each kind of work took since the reset.")]
    public string Inspect() => $"last: {last}\n{fall.Inspect()}";

    private void Cue(float seconds)
    {
        if (showAt < 0) return;
        double next = showAt + seconds;
        foreach ((double at, Func<Rockfall, string> act) in Show)
            if (at >= showAt && at < next) last = act(fall);
        showAt = next;
    }

    private Vector3 Forward => new(
        MathF.Sin(aim.YawRadians) * MathF.Cos(aim.PitchRadians), MathF.Sin(aim.PitchRadians), -MathF.Cos(aim.YawRadians) * MathF.Cos(aim.PitchRadians));

    private Vector3 Right => new(MathF.Cos(aim.YawRadians), 0, MathF.Sin(aim.YawRadians));

    private CameraDescriptor Camera()
    {
        CameraQueries.TryLookAtPose(eye, eye + Forward, 0, out CameraPose pose);
        return new(pose, CameraBasisMode.Derived, default, new(CameraProjectionKind.Perspective, FieldOfView, 0, Near, Far), CameraViewports.Full);
    }
}
