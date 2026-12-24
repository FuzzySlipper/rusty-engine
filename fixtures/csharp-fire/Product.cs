using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Application;
using Rusty.Engine.Debugging;
using Rusty.Engine.Input;

namespace CsharpFire;

/// <summary>Things to set on fire: a house of books and timber that smokes, chars and comes down, and a dry field in the wind.</summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const string Stream = "fire", Contract = "fire.hud.v1", FirstPlay = "house";
    private const double FieldOfView = 55, Near = 0.05, Far = 3_000;
    private const float FogReach = 30, TorchWatts = 25_000;
    private const ulong Hand = 1;

    private readonly IEngineContext engine;
    private readonly Flames flames;
    private readonly Camera camera;
    private readonly UiStream hud;
    private readonly UiProjectionPublisher hudPublisher;
    private readonly UiValueBuilder hudValue = new();
    private readonly FpsInput input = new(FpsInputConfig.Standard);
    private readonly List<Burning> burning = [];

    private Play play;
    private string playing = FirstPlay;
    private Vector3 eye;
    private LookState aim;
    private double showAt = -1;

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        engine.CameraView.SetToneMapping(new(ToneMappingOperator.AcesFilmic, 1));
        engine.CameraView.SetVolumetricFog(new(0, new(0.6f), 0.2f, 0, 0, FogReach, 1));
        flames = new(engine);
        camera = engine.CameraView.CreateCamera(Camera());
        engine.CameraView.SetActiveCamera(camera);
        play = Make(playing);
        hud = engine.Ui.OpenStream(new UiStreamRequest(Stream, Contract));
        hudPublisher = new(engine.Ui, hud);
        View(play.Views.Keys.First());
    }

    public ProductUpdateResult Update(ProductUpdate update)
    {
        FpsInputFrame frame = input.Consume(update.Input, (float)update.Facts.HostElapsedSeconds);
        aim = input.IntegrateLook(aim, frame).After;
        PhysicalInputState keys = input.Physical;
        // A tap that came and went between two updates counts too.
        bool Down(KeyboardControl key) => keys.Held(key) || keys.Pressed(key);
        // The torch is lit while the button is down, on whatever is ahead.
        if (keys.Held(PointerButton.Primary) && play.Aim(eye, Forward) is { } point) engine.Fire.SetTorch(play.Fire, Hand, point, TorchWatts);
        else if (keys.Released(PointerButton.Primary)) engine.Fire.RemoveTorch(play.Fire, Hand);
        if (Down(KeyboardControl.KeyG) && play.Aim(eye, Forward) is { } wet) play.Splash(wet);
        if (Down(KeyboardControl.KeyO) && play.Aim(eye, Forward) is { } oil) play.Pour(oil);
        if (keys.Pressed(KeyboardControl.KeyH)) Show(playing);
        if (keys.Pressed(KeyboardControl.KeyF)) Reset(playing == "house" ? "field" : "house");
        if (keys.Pressed(KeyboardControl.KeyR)) Reset(playing);
        for (int index = 0; index < ViewKeys.Length && index < play.Views.Count; index++)
            if (keys.Pressed(ViewKeys[index])) View(play.Views.Keys.ElementAt(index));
        for (uint step = 0; step < update.Facts.AdmittedStepCount; step++)
        {
            float seconds = (float)update.Facts.FixedDeltaSeconds;
            float speed = (playing == "house" ? 3 : 7) * (keys.Held(KeyboardControl.ShiftLeft) ? 3 : 1);
            eye += (Forward * frame.Movement.Y + Right * frame.Movement.X) * speed * seconds;
            Prompt(seconds);
            play.Step(seconds);
            burning.Clear();
            play.Gather(burning);
            flames.Step(burning, play.Blocks, play.Place is null, seconds);
            foreach (Vector3 at in play.Smoulder()) flames.Coals(at, 0.25f, 2);
        }
        engine.CameraView.UpdateCamera(new(camera, Camera()));
        play.Update();
        PublishHud();
        return ProductUpdateResult.None;
    }

    public void Start() { }
    public void Pause() => input.Physical.Clear();
    public void Resume() { }
    public void Restart() { }
    public void Shutdown() { }

    public void Dispose()
    {
        hud.Dispose();
        play.Dispose();
        flames.Dispose();
        camera.Dispose();
    }

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);

    [DebugCommand("fire.play", Description = "Starts over and plays the show of the house or the field.")]
    public string Show(string name)
    {
        string answer = Reset(name);
        showAt = 0;
        return answer;
    }

    [DebugCommand("fire.reset", Description = "Starts over with an unburnt house or field.")]
    public string Reset(string name)
    {
        if (name is not ("house" or "field")) return $"no play {name}: house or field";
        play.Dispose();
        play = Make(name);
        if (name != playing) View(play.Views.Keys.First());
        playing = name;
        showAt = -1;
        return name;
    }

    [DebugCommand("fire.view", Description = "Looks from one of the play's fixed places, which its answer names.")]
    public string View(string name)
    {
        if (play.Views.TryGetValue(name, out (Vector3 Eye, Vector3 Target) view)) LookFrom(view.Eye, view.Target);
        return string.Join(' ', play.Views.Keys);
    }

    [DebugCommand("fire.look", Description = "Looks from a point at another, in metres.")]
    public string LookAt(float x, float y, float z, float towardX, float towardY, float towardZ)
    {
        LookFrom(new(x, y, z), new(towardX, towardY, towardZ));
        return "";
    }

    [DebugCommand("fire.torch", Description = "Holds a torch of the given watts at a point in metres; none with 0.")]
    public string Torch(float x, float y, float z, float watts)
    {
        if (watts > 0) engine.Fire.SetTorch(play.Fire, Play.Match, new(x, y, z), watts);
        else engine.Fire.RemoveTorch(play.Fire, Play.Match);
        return Inspect();
    }

    [DebugCommand("fire.splash", Description = "Throws water at a point in metres.")]
    public string Splash(float x, float y, float z)
    {
        play.Splash(new(x, y, z));
        return Inspect();
    }

    [DebugCommand("fire.pour", Description = "Pours oil at a point in metres.")]
    public string Pour(float x, float y, float z)
    {
        play.Pour(new(x, y, z));
        return Inspect();
    }

    [DebugCommand("fire.inspect", Description = "Read-only: what burns, what became of the place and what it all costs.")]
    public string Inspect()
    {
        FireReadout fire = engine.Fire.Read(play.Fire);
        return string.Join('\n',
            $"fire: {fire.Burning} burning, {fire.Watts / 1e6:F2} MW, {fire.Released / 1e6:F0} MJ so far; caught {fire.Caught}, burnt {fire.Burnt}",
            play.Inspect(),
            $"cost: {fire.StepMicroseconds} us a step, load {fire.Load:P2}, {fire.Awake} of {fire.Chunks} chunks awake; {fire.PendingSeconds:F1} s behind, {fire.DroppedSeconds:F1} s dropped; at rest {fire.AtRest}");
    }

    private static readonly KeyboardControl[] ViewKeys = [KeyboardControl.Digit1, KeyboardControl.Digit2, KeyboardControl.Digit3, KeyboardControl.Digit4];

    private Play Make(string name) => name == "field" ? new Field(engine, camera) : new House(engine);

    private void Prompt(float seconds)
    {
        if (showAt < 0) return;
        double next = showAt + seconds;
        foreach (Cue cue in play.Show)
            if (cue.At >= showAt && cue.At < next) cue.Do();
        showAt = next;
    }

    private void LookFrom(Vector3 from, Vector3 at)
    {
        eye = from;
        Vector3 along = at - from;
        aim = new(MathF.Atan2(along.X, -along.Z), MathF.Atan2(along.Y, new Vector2(along.X, along.Z).Length()));
    }

    private Vector3 Forward => new(
        MathF.Sin(aim.YawRadians) * MathF.Cos(aim.PitchRadians), MathF.Sin(aim.PitchRadians), -MathF.Cos(aim.YawRadians) * MathF.Cos(aim.PitchRadians));

    private Vector3 Right => new(MathF.Cos(aim.YawRadians), 0, MathF.Sin(aim.YawRadians));

    private CameraDescriptor Camera()
    {
        CameraQueries.TryLookAtPose(eye, eye + Forward, 0, out CameraPose pose);
        return new(pose, CameraBasisMode.Derived, default, new(CameraProjectionKind.Perspective, FieldOfView, 0, Near, Far), CameraViewports.Full);
    }

    private void PublishHud()
    {
        FireReadout fire = engine.Fire.Read(play.Fire);
        FireSample here = engine.Fire.Sample(play.Fire, eye);
        SmokeSample air = play.Place is { } place ? engine.Smoke.Sample(place, eye) : default;
        hudValue.Clear();
        uint root = hudValue.Object(
            ("burning", hudValue.Number(fire.Burning)),
            ("watts", hudValue.Number(fire.Watts)),
            ("burnt", hudValue.Number(fire.Burnt)),
            ("glare", hudValue.Number(here.Glare)),
            ("smoke", hudValue.Number(air.Smoke)),
            ("warmth", hudValue.Number(air.Warmth)),
            ("load", hudValue.Number(fire.Load)));
        hudPublisher.Publish(hudValue, root);
    }
}
