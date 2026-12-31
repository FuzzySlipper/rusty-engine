using System.Numerics;

namespace CsharpHandoff;

/// <summary>One foot on the ground: under the ankle, and the way it points.</summary>
internal readonly record struct Print(Vector3 At, float Yaw)
{
    /// <summary>One given about somebody who stands at the origin with a yaw of 0, about one who stands elsewhere.</summary>
    public Print Under(Stance stands) => new(stands.At + Vector3.Transform(At, Quaternion.CreateFromAxisAngle(Vector3.UnitY, -stands.Yaw)), Yaw + stands.Yaw);
    public static Print Mix(Print one, Print other, float part) => new(Vector3.Lerp(one.At, other.At, part), one.Yaw + Stance.Turn(one.Yaw, other.Yaw) * part);
}

/// <summary>How somebody steps: what the walking clip was made for, and where both feet are in it and standing.</summary>
/// <param name="Stride">Metres of two steps, <paramref name="Seconds"/> long.</param>
/// <param name="Lifts">When in the clip each foot leaves the ground, as a part of it, left first,</param>
/// <param name="Lands">and when it is put down.</param>
/// <param name="Stands">Both feet of one who stands at the origin with a yaw of 0,</param>
/// <param name="Walks">and in the middle of the time each is on the ground, walking.</param>
internal sealed record Gait(float Stride, float Seconds, float[] Lifts, float[] Lands, Print[] Stands, Print[] Walks)
{
    /// <summary>A grown person, for where nobody is drawn.</summary>
    public static readonly Gait Usual = new(1.38f, 1.067f, [0.87f, 0.39f], [0.33f, 0.83f],
        [new(new(-0.15f, 0, 0.07f), -0.2f), new(new(0.15f, 0, 0.07f), 0.2f)], [new(new(-0.09f, 0, 0.04f), -0.1f), new(new(0.09f, 0, 0.04f), 0.1f)]);
}

/// <summary>A foot as it is now.</summary>
/// <param name="Sole">Where it is flat, or would be.</param>
/// <param name="Lift">Metres it is held off the ground.</param>
/// <param name="Roll">How far it is rolled, in radians: up over the heel, or below 0 over the ball.</param>
/// <param name="Down">Whether it is on the ground, and so has to stay where it is.</param>
internal readonly record struct Foot(Print Sole, float Lift, float Roll, bool Down)
{
    public bool Flat => Down && Roll == 0;
}

/// <summary>
/// Puts the feet of one whom something else moves. A foot stays where it is put until it is its turn, and is then put where
/// the body is going to be in the middle of the time the foot will stand there. So the same rule walks, turns on the spot,
/// takes the last short steps to a stop and sets the feet as they are to stand, and what it never does is move a foot that
/// is on the ground.
/// </summary>
internal sealed class Steps(Gait gait)
{
    /// <summary>The part of the clip's cadence at which one steps who goes nowhere, and the one at which he or she turns.</summary>
    private const float SlowCadence = 0.85f, TurnCadence = 1.15f;
    private const float Goes = 0.03f, InPlace = 0.004f, Straight = 0.02f, Raised = 0.05f, LeastTurn = 0.05f;
    /// <summary>The part of its turn within which a foot may still be lifted, and how little of a walk it must be for the turns to begin anew.</summary>
    private const float NotTooLate = 0.4f, HardlyWalks = 0.2f;
    /// <summary>The part of its way after which a foot comes down where it was going, whatever the body does then.</summary>
    private const float Committed = 0.85f;
    /// <summary>The part of its way in which a foot that was lifted flat comes to roll as in a stride.</summary>
    private const float Straightens = 0.5f;
    /// <summary>How fast the place a foot is going to moves when the body changes its mind.</summary>
    private const float MindChanges = 3;
    private const float Degrees = MathF.PI / 180;
    /// <summary>The roll of a foot over the time it is down, and over the time it is not, for one who walks as the clip does.</summary>
    private static readonly (float At, float Roll)[] WhileDown = [(0, 20 * Degrees), (0.13f, 0), (0.52f, 0), (0.8f, -20 * Degrees), (1, -52 * Degrees)];
    private static readonly (float At, float Roll)[] WhileUp = [(0, -52 * Degrees), (0.12f, -58 * Degrees), (0.5f, -8 * Degrees), (0.82f, 26 * Degrees), (1, 20 * Degrees)];

    private readonly Foot[] feet = new Foot[2];
    private readonly bool[] up = new bool[2];
    /// <summary>Where a foot that is up is going.</summary>
    private readonly Print[] goals = new Print[2];
    /// <summary>How far into its turn each foot was when it was lifted.</summary>
    private readonly float[] since = new float[2];
    /// <summary>What a foot was rolled, when it was lifted, beyond what one is that comes out of a stride.</summary>
    private readonly float[] beyond = new float[2];
    /// <summary>Whether a foot stayed where it was when it was its turn, and so does not come down on its heel.</summary>
    private readonly bool[] stayed = [true, true];
    private bool idle = true;

    /// <summary>Where in the walking clip the body is, and how much of a walk it is: 0 standing, 1 as fast as the clip.</summary>
    public float Phase { get; private set; }
    public float Walks { get; private set; }
    public bool Planted => idle;
    public Foot Of(int side) => feet[side];

    public void Appear(Stance stands)
    {
        for (int side = 0; side < feet.Length; side++)
        {
            feet[side] = new(gait.Stands[side].Under(stands), 0, 0, true);
            (up[side], stayed[side]) = (false, true);
        }
        (idle, Walks) = (true, 0);
    }

    /// <summary>One step of the simulation, with where the body is, how fast it goes and turns, and where it will be after so many seconds.</summary>
    public void Step(float speed, float turning, Func<float, Stance> ahead, float seconds)
    {
        float natural = gait.Stride / gait.Seconds;
        Walks = MathF.Min(1, speed / natural);
        bool moves = speed > Goes || MathF.Abs(turning) > LeastTurn;
        if (idle || moves && !up[0] && !up[1] && Walks < HardlyWalks)
        {
            // The foot that has farther to go goes first. The clip is not seen yet, so it may begin anywhere.
            int first = Farther(ahead);
            if (first < 0 && idle) return;
            if (first >= 0) (idle, Phase) = (false, gait.Lifts[first]);
        }
        float cadence = float.Lerp(MathF.Abs(turning) > LeastTurn ? TurnCadence : SlowCadence, 1, Walks) / gait.Seconds;
        Phase = (Phase + cadence * seconds) % 1;
        for (int side = 0; side < feet.Length; side++)
        {
            float lifts = gait.Lifts[side], swing = Part(gait.Lands[side] - lifts), into = Part(Phase - lifts);
            float stays = (1 - swing) / cadence;
            if (!up[side] && !up[1 - side] && into < swing * NotTooLate)
            {
                // Its turn; it stays where it is if that is where it would be put.
                goals[side] = Wanted(side, ahead((swing - into) / cadence + stays / 2), Walks);
                up[side] = !Near(feet[side].Sole, goals[side]);
                (stayed[side], since[side], beyond[side]) = (!up[side], into, feet[side].Roll - WhileUp[0].Roll * Walks);
            }
            if (up[side] && into >= swing)
            {
                up[side] = false;
                feet[side] = feet[side] with { Sole = goals[side] };
            }
            if (up[side])
            {
                float swings = swing - since[side], part = (into - since[side]) / swings, before = MathF.Max(0, part - cadence * seconds / swings);
                if (part < Committed)
                {
                    Print wanted = Wanted(side, ahead((swing - into) / cadence + stays / 2), Walks);
                    goals[side] = Print.Mix(goals[side], wanted, MathF.Min(1, MindChanges * seconds / MathF.Max(MindChanges * seconds, Off(goals[side], wanted))));
                }
                // It goes on from where it is, so a body that changes its mind bends the foot's way and does not break it.
                float nearer = 1 - (1 - Ease(part)) / (1 - Ease(before));
                feet[side] = new(Print.Mix(feet[side].Sole, goals[side], nearer), Raised * MathF.Pow(MathF.Sin(part * MathF.PI), 2), Along(WhileUp, part) * Walks + beyond[side] * (1 - Ease(MathF.Min(1, part / Straightens))), false);
            }
            else
            {
                // One whose turn has come and who still waits for the other foot is on its ball.
                float roll = into < swing ? WhileDown[^1].Roll * (stayed[side] ? 1 - Ease(MathF.Min(1, into / (swing * NotTooLate))) : 1) : Along(WhileDown, (into - swing) / (1 - swing));
                feet[side] = feet[side] with { Lift = 0, Roll = (stayed[side] ? MathF.Min(0, roll) : roll) * Walks, Down = true };
            }
        }
        idle = !moves && !up[0] && !up[1] && Farther(ahead) < 0;
    }

    /// <summary>Where a foot goes for one who will then be there: narrower and straighter the more it is a walk.</summary>
    private Print Wanted(int side, Stance body, float walks) => Print.Mix(gait.Stands[side], gait.Walks[side], walks).Under(body);

    /// <summary>The foot that is farther from where it is to stand a moment from now, or neither when both are there.</summary>
    private int Farther(Func<float, Stance> ahead)
    {
        Stance soon = ahead(gait.Seconds / 2);
        float left = Off(0), right = Off(1);
        return left <= 1 && right <= 1 ? -1 : left > right ? 0 : 1;

        float Off(int side)
        {
            Print to = gait.Stands[side].Under(soon);
            return MathF.Max(Vector3.Distance(feet[side].Sole.At, to.At) / InPlace, MathF.Abs(Stance.Turn(feet[side].Sole.Yaw, to.Yaw)) / Straight);
        }
    }

    private static float Off(Print one, Print other) => MathF.Max(Vector3.Distance(one.At, other.At), MathF.Abs(Stance.Turn(one.Yaw, other.Yaw)) / 2);
    private static bool Near(Print one, Print other) => Vector3.Distance(one.At, other.At) < InPlace && MathF.Abs(Stance.Turn(one.Yaw, other.Yaw)) < Straight;
    private static float Part(float phase) => phase - MathF.Floor(phase);
    private static float Ease(float part) => part * part * (3 - 2 * part);

    private static float Along((float At, float Roll)[] curve, float at)
    {
        int next = 1;
        while (next < curve.Length - 1 && at > curve[next].At) next++;
        ((float from, float one), (float to, float other)) = (curve[next - 1], curve[next]);
        return float.Lerp(one, other, Ease(Math.Clamp((at - from) / (to - from), 0, 1)));
    }
}
