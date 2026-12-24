using System.Diagnostics;
using System.Globalization;
using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Debugging;
using Rusty.Engine.Heightfields;
using Rusty.Engine.Input;

namespace CsharpForest;

/// <summary>
/// A wooded valley of four species (#12192): thousands of trees standing on a heightfield, drawn near as
/// their own meshes and farther as lighter ones and as cards baked from them, felled one by one. Every way
/// of drawing them is behind the same views and routes, so each can be seen against the trees' own meshes.
/// </summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const uint GroundCells = 32, GroundIndex = 0;
    private static readonly HeightfieldRing[] Rings = [new(1, 72), new(4, 520), new(16, 2_200), new(64, 9_000)];
    private const double FieldOfView = 60, NearClip = .1, FarClip = 12_000;
    private const float GroundTileMetres = 4, GroundRoughness = .95f, GroundTiling = 1;
    private const ulong SunId = 1;
    private const float SunIntensity = 3.4f, SunRange = 420, SkyIntensity = 1, Exposure = 1.1f, SunRadius = .5f, SunHalo = .5f, SunRadiance = 60;
    private const float DefaultSunElevation = 34, DefaultSunAzimuth = 130, LowSunElevation = 13;
    private static readonly Vector3 SunColor = new(1, .94f, .84f);
    private static readonly Color Haze = new(.6f, .7f, .8f, 1);
    private const float HazeDensity = 1f / 5_200;
    private static readonly Vector2 WindDirection = new(.8f, .6f);
    private const float DefaultWind = .5f, Gust = .5f;
    private const float WalkSpeed = 3, RunSpeed = 14, EyeHeight = 1.7f, FellReach = 45, FellCone = .12f;
    private const double DefaultAway = 95, DefaultElevation = 12;
    private static readonly KeyboardControl[] ViewKeys =
        [KeyboardControl.Digit1, KeyboardControl.Digit2, KeyboardControl.Digit3, KeyboardControl.Digit4, KeyboardControl.Digit5];
    private static readonly Vector3 PlotMiddle = new(0, 7, 0);
    private const string PlotView = "species", WalkingView = "walker";

    private readonly IEngineContext engine;
    private readonly Camera camera;
    private readonly Light sun;
    private readonly Heightfield ground;
    private readonly HeightfieldStreamer groundStreamer;
    private Species[] species;
    private Forest forest;
    private TreeSet trees;
    private readonly Falling falling;
    private readonly FpsInput input = new(FpsInputConfig.Standard);
    private Plot? plot;
    private LookState aim;
    private Vector3 walker;
    private Sight sight;
    private string view = "hillside";
    private string? route;
    private double routeSeconds;
    private bool routeHeld, shown = true;
    private Vector3 about = PlotMiddle;
    private double azimuth, elevation = DefaultElevation, away = DefaultAway;
    private float sunElevation = DefaultSunElevation, sunAzimuth = DefaultSunAzimuth, wind = DefaultWind;
    private double fellMilliseconds;

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        Color white = new(1, 1, 1, 1);
        engine.CameraView.SetSkyBackground(engine.Graphics.OpenResource(new("sky.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle);
        engine.CameraView.SetSkyLight(new(SkyIntensity));
        engine.CameraView.SetAtmosphere(new(0, 0, Haze, 0, SunRadius, SunHalo) { SunRadiance = SunRadiance });
        engine.CameraView.SetToneMapping(new(ToneMappingOperator.AcesFilmic, Exposure));
        engine.CameraView.SetFog(new(FogMode.ExponentialSquared, Haze, 0, 0, HazeDensity));
        sun = engine.Graphics.CreateLight(Sun());
        engine.RendererSettings.Set(engine.RendererSettings.Read().Requested with { Antialiasing = Antialiasing.Temporal });
        engine.CameraView.SetWind(new(WindDirection, wind, Gust));

        sight = Views.Fixed[view];
        walker = sight.Eye;
        camera = engine.CameraView.CreateCamera(Descriptor());
        engine.CameraView.SetActiveCamera(camera);

        RenderResource litter = engine.Graphics.OpenResource(new("ground.png", TextureFilter.Linear, TextureWrap.Repeat)).Handle;
        Material earth = engine.Graphics.CreateMaterial(new MaterialRequest(white, litter, GroundRoughness, white, Vector3.Zero, 0, false)
            with { TextureScale = new(1 / GroundTileMetres), StochasticTiling = GroundTiling });
        ground = engine.Heightfield.Create(new HeightfieldCreateRequest(GroundCells, Rings, new HeightfieldMaterial[] { new(GroundIndex, earth) },
            RenderLayer.Scene, Vector3.Zero, 1, HeightfieldFocus.Following(camera)));
        groundStreamer = new(engine.Heightfield, ground, new DrawnLand());
        species = Species.All(engine, trees);
        forest = new(engine, species, Species.Levels(trees), camera);
        falling = new(engine);
    }

    public void Start() { }

    public ProductUpdateResult Update(ProductUpdate update)
    {
        float seconds = (float)(update.Facts.FixedDeltaSeconds * update.Facts.AdmittedStepCount);
        FpsInputFrame frame = input.Consume(update.Input, (float)update.Facts.HostElapsedSeconds);
        aim = input.IntegrateLook(aim, frame).After;
        Choose();
        if (route is not null && !routeHeld) routeSeconds += seconds;
        if (view == WalkingView) Walk(frame, seconds);
        sight = route is not null ? Views.Along(route, routeSeconds)
            : view == PlotView ? Views.Round(about, azimuth, elevation, away)
            : view == WalkingView ? new(walker, walker + Facing().Forward)
            : Views.Fixed[view];
        engine.CameraView.UpdateCamera(new(camera, Descriptor()));
        falling.Step(seconds);
        groundStreamer.Update();
        forest.Update();
        plot?.Update();
        return ProductUpdateResult.None;
    }

    public void Pause() => input.Physical.Clear();
    public void Resume() { }
    public void Restart() { }
    public void Shutdown() { }

    public void Dispose()
    {
        plot?.Dispose();
        forest.Dispose();
        foreach (Species kind in species) kind.Dispose();
        groundStreamer.Dispose();
        ground.Dispose();
    }

    private void Choose()
    {
        PhysicalInputState keys = input.Physical;
        for (int index = 0; index < ViewKeys.Length; index++)
            if (keys.Pressed(ViewKeys[index])) View(Views.Fixed.Keys.ElementAt(index));
        if (keys.Pressed(KeyboardControl.Digit6)) View(PlotView);
        if (keys.Pressed(KeyboardControl.KeyQ)) View(WalkingView);
        if (keys.Pressed(KeyboardControl.KeyV)) Draw((Detail)(((int)forest.Detail + 1) % Enum.GetValues<Detail>().Length));
        if (keys.Pressed(KeyboardControl.KeyF)) FellAhead();
        // Walking takes over from a view or a route.
        bool walks = keys.Held(KeyboardControl.KeyW) || keys.Held(KeyboardControl.KeyA) || keys.Held(KeyboardControl.KeyS) || keys.Held(KeyboardControl.KeyD);
        if (walks && view != WalkingView) View(WalkingView);
    }

    private void Walk(FpsInputFrame frame, float seconds)
    {
        LookReceipt facing = Facing();
        Vector3 ahead = Vector3.Cross(Vector3.UnitY, facing.Right);
        Vector3 step = ((ahead * frame.Movement.Y) + (facing.Right * frame.Movement.X)) * (frame.SprintHeld ? RunSpeed : WalkSpeed) * seconds;
        walker = Land.Point(walker.X + step.X, walker.Z + step.Z, EyeHeight);
    }

    private LookReceipt Facing() => Look.Rebase(new(aim, aim, FpsInputConfig.Standard.PointerLookConfig));

    private CameraDescriptor Descriptor()
    {
        CameraQueries.TryLookAtPose(sight.Eye, sight.Target, 0, out CameraPose pose);
        return new(pose, CameraBasisMode.Derived, default,
            new(CameraProjectionKind.Perspective, FieldOfView, 0, NearClip, FarClip), CameraViewports.Full);
    }

    private LightRequest Sun()
    {
        (double rise, double level) = Math.SinCos(sunElevation * Math.PI / 180);
        (double sine, double cosine) = Math.SinCos(sunAzimuth * Math.PI / 180);
        Vector3 travel = -new Vector3((float)(sine * level), (float)rise, (float)(cosine * level));
        return new(SunId, false, 0, new LightDescriptor(LightKind.Directional, SunColor, SunIntensity, true, Vector3.Zero, travel,
            true, SunRange, 0, 0, 0, LightShadowIntent.Requested));
    }

    /// <summary>Fells the tree nearest the middle of the view, which falls away from the camera.</summary>
    private string FellAhead()
    {
        Vector3 forward = Vector3.Normalize(sight.Target - sight.Eye);
        Vector2 eye = new(sight.Eye.X, sight.Eye.Z), ahead = Vector2.Normalize(new(forward.X, forward.Z));
        (double score, Standing tree) best = (FellCone, default);
        foreach (Standing tree in Land.Trees(eye.X - FellReach, eye.Y - FellReach, 2 * FellReach, forest.Spacing))
        {
            Vector2 to = new((float)tree.X - eye.X, (float)tree.Z - eye.Y);
            float distance = to.Length();
            if (tree.Species == Land.Shrub || distance > FellReach || Vector2.Dot(to, ahead) <= 0) continue;
            double aside = Math.Abs((to.X * ahead.Y) - (to.Y * ahead.X)) / distance;
            double score = aside + (distance / FellReach * FellCone * .5);
            if (score < best.score && !felled.Contains((tree.X, tree.Z))) best = (score, tree);
        }

        if (best.tree.Species == 0) return "no tree ahead";
        felled.Add((best.tree.X, best.tree.Z));
        return Fell(best.tree.X, best.tree.Z, .02);
    }

    private readonly HashSet<(double X, double Z)> felled = [];

    private string Fell(double x, double z, double radius)
    {
        long began = Stopwatch.GetTimestamp();
        List<(Species Species, VegetationCopy Tree)> trees = forest.Fell(x, z, radius);
        fellMilliseconds = Stopwatch.GetElapsedTime(began).TotalMilliseconds;
        foreach ((Species kind, VegetationCopy tree) in trees)
            falling.Fell(kind, tree, new((float)tree.X - sight.Eye.X, (float)tree.Z - sight.Eye.Z));
        return Text($"felled {trees.Count} at {x:F1},{z:F1} in {fellMilliseconds:F3} ms");
    }

    private static string Text(FormattableString text) => text.ToString(CultureInfo.InvariantCulture);

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);

    [DebugCommand("forest.inspect", Description = "Read-only: the view, how the trees are drawn, and the field's tiles, copies and work.")]
    public string Inspect()
    {
        VegetationReadout field = forest.Read();
        HeightfieldReadout land = engine.Heightfield.Read(ground);
        return Text($"trees={trees} view={view} route={route ?? "none"} at={routeSeconds:F2} eye={sight.Eye.X:F1},{sight.Eye.Y:F1},{sight.Eye.Z:F1} detail={forest.Detail} ownMetres={forest.OwnMetres} casting={forest.Casting} shadowCards={forest.ShadowCardTexels} close={forest.ClosePixels} middle={forest.MiddlePixels} card={forest.CardPixels} far={forest.FarPixels} cards={forest.Card.Views}x{forest.Card.Texels} spacing={forest.Spacing} reach={forest.Reach} tiles={field.Tiles} pending={field.PendingTiles} deferred={field.Deferred} patches={field.Patches} trees={field.Instances} overBudget={field.OverBudget} placeMs={field.PlacementMicroseconds / 1e3:F2} groundSettled={land.Settled} fellMs={fellMilliseconds:F3} sun={sunElevation},{sunAzimuth} wind={wind}");
    }

    [DebugCommand("forest.view", Description = "Where the camera stands: hillside, stand, below, over, edge, glade, species (the comparison plot) or walker.")]
    public string View(string name)
    {
        if (name != PlotView && name != WalkingView && !Views.Fixed.ContainsKey(name))
            return $"the views are {string.Join(", ", Views.Fixed.Keys)}, {PlotView} and {WalkingView}";
        if (name == WalkingView && view != WalkingView)
        {
            // From where the camera is, facing as it does.
            Vector3 forward = Vector3.Normalize(sight.Target - sight.Eye);
            walker = Land.Point(sight.Eye.X, sight.Eye.Z, EyeHeight);
            aim = new(MathF.Atan2(-forward.X, -forward.Z), MathF.Asin(forward.Y));
        }

        view = name;
        route = null;
        if (name == PlotView) plot ??= new(engine, species);
        else
        {
            plot?.Dispose();
            plot = null;
        }

        return Inspect();
    }

    [DebugCommand("forest.round", Description = "Looks at the comparison plot from an azimuth and elevation in degrees and a distance in metres. Rows are oak, pine, birch and shrub; columns own mesh, lighter mesh, near, standard and far cards and the nearest view alone.")]
    public string Round(float degrees, float above, float metres)
    {
        (about, azimuth, elevation, away) = (PlotMiddle, degrees, above, metres);
        return View(PlotView);
    }

    [DebugCommand("forest.tree", Description = "Looks at one tree of the comparison plot: its row (0 to 3) and column (0 to 5), a height on it in metres, and an azimuth and elevation in degrees and a distance in metres to see it from.")]
    public string Tree(int row, int column, float height, float degrees, float above, float metres)
    {
        (about, azimuth, elevation, away) = (Plot.At(row, column) with { Y = height }, degrees, above, metres);
        return View(PlotView);
    }

    [DebugCommand("forest.route", Description = "Moves the camera along pan, walk, fly, turn or approach from its start; none stops it.")]
    public string Route(string name)
    {
        if (name == "none") route = null;
        else if (Views.Routes.Contains(name)) (route, routeSeconds, routeHeld) = (name, 0, false);
        else return $"the routes are {string.Join(", ", Views.Routes)} and none";
        return Inspect();
    }

    [DebugCommand("forest.at", Description = "Holds the camera at this many seconds along its route; below zero lets it go on from there.")]
    public string At(float seconds)
    {
        routeHeld = seconds >= 0;
        if (routeHeld) routeSeconds = seconds;
        return Inspect();
    }

    [DebugCommand("forest.detail", Description = "How trees are drawn: Meshes (their own at every distance; the film trees' to 40 m, then cards), NearestView (own, then the nearest baked view from 120 m; the film trees' from 40 m) or Sizes (own, lighter, cards by size on screen).")]
    public string Draw(Detail detail)
    {
        forest.Draw(detail);
        return Inspect();
    }

    [DebugCommand("forest.sizes", Description = "Where the closer lighter mesh, the lighter mesh, the cards and the far cards start, in pixels high in a 1080-line view, and which cards come first: near, standard or far. The closer mesh (0: none) takes the far cards' level; only the film trees have one.")]
    public string Sizes(float close, float middle, float card, float far, string cards)
    {
        forest.Size(close, middle, card, far, cards switch { "near" => VegetationCards.Near, "far" => VegetationCards.Far, _ => VegetationCards.Standard });
        return Inspect();
    }

    [DebugCommand("forest.trees", Description = "What the woods are made of: Stylised, or Film (trees of 2 to 4 million triangles; fetch-trees.py and convert-trees.py first). Reports how long loading each tree took the call; they draw once they are uploaded.")]
    public string Trees(TreeSet set)
    {
        if (set != trees)
        {
            // The new set first: when its files are not there the woods stay as they are.
            Species[] next = Species.All(engine, set);
            falling.Clear();
            plot?.Dispose();
            (double spacing, float reach, Detail detail, Casting casting) = (forest.Spacing, forest.Reach, forest.Detail, forest.Casting);
            forest.Dispose();
            foreach (Species kind in species) kind.Dispose();
            (species, trees) = (next, set);
            forest = new(engine, species, Species.Levels(trees), camera);
            forest.Plant(spacing, reach);
            forest.Draw(detail);
            forest.Cast(casting, forest.ShadowCardTexels);
            forest.Show(shown);
            plot = view == PlotView ? new(engine, species) : null;
        }

        return string.Join(" | ", species.Select(kind => $"{kind.Name}: {kind.Cost}"));
    }

    [DebugCommand("forest.lighten", Description = "Makes the lighter mesh of one row (0 to 3) again, of these shares (0 to 1) of the leaves and of the branches' triangles; they are 1 and 0.2 to begin with. A film tree's is made with its files.")]
    public string Lighten(int row, float leaves, float branches)
    {
        if (!species[row].Lighten(leaves, branches)) return $"{species[row].Name} comes with its lighter meshes, which convert-trees.py makes";
        forest.Draw(forest.Detail);
        if (plot is not null)
        {
            plot.Dispose();
            plot = new(engine, species);
        }

        return $"{species[row].Name}: {species[row].Cost}";
    }

    [DebugCommand("forest.casting", Description = "What trees cast shadows as: None, AsDrawn (the level each is drawn at) or BySize (an opaque mesh, then cards facing the sun for a tree of no more shadow texels than given, 48 to begin with, 128 for the film ones).")]
    public string Cast(Casting casting, float cardTexels)
    {
        forest.Cast(casting, cardTexels);
        return Inspect();
    }

    [DebugCommand("forest.plant", Description = "Plants the woods again: a tree at most every so many metres (6.5), out to a reach in metres (2500).")]
    public string Plant(float spacing, float reach)
    {
        forest.Plant(spacing, reach);
        return Inspect();
    }

    [DebugCommand("forest.show", Description = "Draws the woods (true) or hides them (false).")]
    public string Show(bool shown)
    {
        this.shown = shown;
        forest.Show(shown);
        return Inspect();
    }

    [DebugCommand("forest.sun", Description = "The sun's elevation and azimuth in degrees; azimuth 0 stands south of the hillside and lights its front, 180 behind it.")]
    public string MoveSun(float above, float degrees)
    {
        (sunElevation, sunAzimuth) = (above, degrees);
        engine.Graphics.UpdateLight(new(sun, Sun()));
        return Inspect();
    }

    [DebugCommand("forest.smooth", Description = "The anti-aliasing: Off, Msaa2, Msaa4, Temporal or Dlss.")]
    public string Smooth(Antialiasing level)
    {
        engine.RendererSettings.Set(engine.RendererSettings.Read().Requested with { Antialiasing = level });
        return Inspect();
    }

    [DebugCommand("forest.wind", Description = "The wind's strength; 0 holds the trees still.")]
    public string Blow(float strength)
    {
        wind = strength;
        engine.CameraView.SetWind(new(WindDirection, strength, strength > 0 ? Gust : 0));
        return Inspect();
    }

    [DebugCommand("forest.fell", Description = "Fells every tree and shrub within a radius of a point so many metres ahead of the camera along the ground; radius 0 fells the tree nearest the middle of the view.")]
    public string Fell(float ahead, float radius)
    {
        if (radius <= 0) return FellAhead();
        Vector2 forward = Vector2.Normalize(new(sight.Target.X - sight.Eye.X, sight.Target.Z - sight.Eye.Z));
        return Fell(sight.Eye.X + (forward.X * ahead), sight.Eye.Z + (forward.Y * ahead), radius);
    }

    [DebugCommand("forest.restore", Description = "Everything felled grows again.")]
    public string Restore()
    {
        const double Everywhere = 1e6;
        felled.Clear();
        falling.Clear();
        return Text($"undid {forest.Restore(0, 0, Everywhere)} fellings");
    }

    [DebugCommand("forest.roots", Description = "How far the trees' feet stand from the drawn ground, by distance from the camera: the median, 95th percentile and worst in metres, and the worst in pixels of a 1080-line view.")]
    public string Roots()
    {
        const double PixelsPerRadian = Forest.ViewHeight / 2 / .57735, PickFrom = 2_000;
        (double From, double To)[] bands = [(0, 60), (60, 250), (250, 900), (900, 2_500)];
        const int PerBand = 400;
        List<string> report = [];
        foreach ((double from, double to) in bands)
        {
            List<(double Metres, double Pixels)> gaps = [];
            double box = Math.Min(to, from + 200);
            foreach (Standing tree in Land.Trees(sight.Eye.X - box, sight.Eye.Z - box, 2 * box, forest.Spacing))
            {
                double distance = Math.Sqrt(Math.Pow(tree.X - sight.Eye.X, 2) + Math.Pow(tree.Z - sight.Eye.Z, 2));
                if (distance < from || distance >= to) continue;
                HeightfieldPickResult hit = engine.Heightfield.Pick(new(ground, new((float)tree.X, (float)PickFrom, (float)tree.Z), -Vector3.UnitY, 0));
                if (!hit.Hit) continue;
                double gap = Math.Abs(Land.Height(tree.X, tree.Z) - hit.Height);
                gaps.Add((gap, gap / Math.Max(distance, 1) * PixelsPerRadian));
                if (gaps.Count == PerBand) break;
            }

            if (gaps.Count == 0) continue;
            double[] metres = gaps.Select(gap => gap.Metres).Order().ToArray();
            report.Add(Text($"{from}-{to}m: n={gaps.Count} median={metres[metres.Length / 2]:F3} p95={metres[(int)(metres.Length * .95)]:F3} worst={metres[^1]:F3} worstPixels={gaps.Max(gap => gap.Pixels):F2}"));
        }

        return string.Join(" | ", report);
    }
}
