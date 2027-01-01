using System.Numerics;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;

/// <summary>
/// A rig contract's joints (names, parents and rest placements) and the GLBs made on them here: a model with a skin of
/// every joint and one triangle on it, or a clip pack of the skeleton alone. No character is in this repository.
/// </summary>
sealed class Skeleton
{
    public const int Keys = 31;
    public const float Seconds = 1;

    private readonly string[] names;
    private readonly int[] parents;
    private readonly Matrix4x4[] rest;

    public Skeleton(string contract)
    {
        using Stream stream = typeof(Skeleton).Assembly.GetManifestResourceStream(contract)!;
        Contract = JsonDocument.Parse(stream).RootElement;
        JsonElement[] joints = [.. Contract.GetProperty("joints").EnumerateArray()];
        names = [.. joints.Select(joint => joint.GetProperty("name").GetString()!)];
        parents = [.. joints.Select(joint => joint.GetProperty("parent").GetString() is { } parent ? Array.IndexOf(names, parent) : -1)];
        // glTF's columns are System.Numerics' rows, so the sixteen numbers lie as they are.
        Matrix4x4[] world = [.. joints.Select(joint =>
        {
            float[] m = [.. joint.GetProperty("world").EnumerateArray().Select(value => value.GetSingle())];
            return new Matrix4x4(m[0], m[1], m[2], m[3], m[4], m[5], m[6], m[7], m[8], m[9], m[10], m[11], m[12], m[13], m[14], m[15]);
        })];
        rest = [.. world.Select((placed, i) => parents[i] < 0 ? placed : placed * Inverse(world[parents[i]]))];
    }

    public JsonElement Contract { get; }
    public IReadOnlyList<string> Names => names;

    /// <summary>The joints at rest, each from its parent.</summary>
    public Pose Rest() => new(this, [.. rest.Select(Split)]);

    /// <summary>A model on the skeleton: its skin and a triangle on <paramref name="skinned"/>.</summary>
    public byte[] Model(string skinned, IReadOnlyDictionary<string, Func<float, Pose>>? clips = null) => Write(skinned, clips, null);

    /// <summary>A clip pack on the skeleton, with its file's <c>asset.extras</c>.</summary>
    public byte[] Pack(IReadOnlyDictionary<string, Func<float, Pose>> clips, JsonNode? extras) => Write(null, clips, extras);

    /// <summary>A pose of the skeleton: each joint's turn and place from its parent.</summary>
    public sealed class Pose(Skeleton skeleton, (Quaternion Turn, Vector3 At)[] joints)
    {
        public (Quaternion Turn, Vector3 At) this[string name]
        {
            get => joints[Array.IndexOf(skeleton.names, name)];
            set => joints[Array.IndexOf(skeleton.names, name)] = value;
        }

        internal (Quaternion Turn, Vector3 At) this[int joint] => joints[joint];

        /// <summary>Turns a joint in its own frame, after the turn it has.</summary>
        public Pose Turn(string name, Quaternion turn)
        {
            (Quaternion was, Vector3 at) = this[name];
            this[name] = (Quaternion.Normalize(was * turn), at);
            return this;
        }

        /// <summary>A joint's turn and place in the rig's space.</summary>
        public (Quaternion Turn, Vector3 At) World(string name)
        {
            int at = Array.IndexOf(skeleton.names, name);
            (Quaternion turn, Vector3 place) = joints[at];
            for (int up = skeleton.parents[at]; up >= 0; up = skeleton.parents[up])
                (turn, place) = (Quaternion.Normalize(joints[up].Turn * turn), joints[up].At + Vector3.Transform(place, joints[up].Turn));
            return (turn, place);
        }
    }

    private byte[] Write(string? skinned, IReadOnlyDictionary<string, Func<float, Pose>>? clips, JsonNode? extras)
    {
        List<byte> bin = [];
        JsonArray views = [], accessors = [];
        int Accessor(IEnumerable<float> values, string shape, int width, bool bounds = false)
        {
            float[] all = [.. values];
            views.Add(new JsonObject { ["buffer"] = 0, ["byteOffset"] = bin.Count, ["byteLength"] = all.Length * sizeof(float) });
            bin.AddRange(all.SelectMany(BitConverter.GetBytes));
            JsonObject accessor = new() { ["bufferView"] = views.Count - 1, ["componentType"] = 5126, ["count"] = all.Length / width, ["type"] = shape };
            if (bounds)
            {
                accessor["min"] = new JsonArray([.. Enumerable.Range(0, width).Select(w => (JsonNode)all.Where((_, i) => i % width == w).Min())]);
                accessor["max"] = new JsonArray([.. Enumerable.Range(0, width).Select(w => (JsonNode)all.Where((_, i) => i % width == w).Max())]);
            }
            accessors.Add(accessor);
            return accessors.Count - 1;
        }
        static float[] Of(Vector3 v) => [v.X, v.Y, v.Z];
        static float[] Turned(Quaternion q) => [q.X, q.Y, q.Z, q.W];
        Pose still = Rest();
        JsonArray nodes = [.. names.Select((name, i) =>
        {
            JsonObject node = new()
            {
                ["name"] = name,
                ["translation"] = new JsonArray([.. Of(still[i].At).Select(v => (JsonNode)v)]),
                ["rotation"] = new JsonArray([.. Turned(still[i].Turn).Select(v => (JsonNode)v)]),
            };
            int[] children = [.. Enumerable.Range(0, names.Length).Where(child => parents[child] == i)];
            if (children.Length > 0) node["children"] = new JsonArray([.. children.Select(child => (JsonNode)child)]);
            return node;
        })];
        JsonArray roots = [0];
        int binds = Accessor(names.SelectMany(name =>
        {
            (Quaternion turn, Vector3 at) = still.World(name);
            Matrix4x4 m = Inverse(Matrix4x4.CreateFromQuaternion(turn) * Matrix4x4.CreateTranslation(at));
            return new[] { m.M11, m.M12, m.M13, 0, m.M21, m.M22, m.M23, 0, m.M31, m.M32, m.M33, 0, m.M41, m.M42, m.M43, 1 };
        }), "MAT4", 16);
        JsonObject document = new()
        {
            ["asset"] = new JsonObject { ["version"] = "2.0" },
            ["scene"] = 0,
            ["skins"] = new JsonArray(new JsonObject { ["joints"] = new JsonArray([.. Enumerable.Range(0, names.Length).Select(i => (JsonNode)i)]), ["skeleton"] = 0, ["inverseBindMatrices"] = binds }),
        };
        if (extras is not null) document["asset"]!["extras"] = extras.DeepClone();
        if (skinned is not null)
        {
            Vector3 at = still.World(skinned).At;
            int positions = Accessor(new[] { at, at + Vector3.UnitX * 0.01f, at + Vector3.UnitY * 0.01f }.SelectMany(Of), "VEC3", 3, bounds: true);
            int normals = Accessor(Enumerable.Repeat(Vector3.UnitZ, 3).SelectMany(Of), "VEC3", 3);
            int weights = Accessor(Enumerable.Repeat(new float[] { 1, 0, 0, 0 }, 3).SelectMany(w => w), "VEC4", 4);
            views.Add(new JsonObject { ["buffer"] = 0, ["byteOffset"] = bin.Count, ["byteLength"] = 12 });
            for (int corner = 0; corner < 3; corner++) bin.AddRange([(byte)Array.IndexOf(names, skinned), 0, 0, 0]);
            accessors.Add(new JsonObject { ["bufferView"] = views.Count - 1, ["componentType"] = 5121, ["count"] = 3, ["type"] = "VEC4" });
            document["meshes"] = new JsonArray(new JsonObject
            {
                ["primitives"] = new JsonArray(new JsonObject
                {
                    ["attributes"] = new JsonObject { ["POSITION"] = positions, ["NORMAL"] = normals, ["WEIGHTS_0"] = weights, ["JOINTS_0"] = accessors.Count - 1 },
                }),
            });
            nodes.Add(new JsonObject { ["name"] = "skin", ["mesh"] = 0, ["skin"] = 0 });
            roots.Add(nodes.Count - 1);
        }
        if (clips is { Count: > 0 })
        {
            int times = Accessor(Enumerable.Range(0, Keys).Select(key => key * Seconds / (Keys - 1)), "SCALAR", 1, bounds: true);
            document["animations"] = new JsonArray([.. clips.Select(clip =>
            {
                Pose[] poses = [.. Enumerable.Range(0, Keys).Select(key => clip.Value(key / (float)(Keys - 1)))];
                JsonArray samplers = [], channels = [];
                for (int joint = 0; joint < names.Length; joint++)
                    foreach (string path in new[] { "rotation", "translation" })
                    {
                        int output = path == "rotation" ? Accessor(poses.SelectMany(pose => Turned(pose[joint].Turn)), "VEC4", 4)
                            : Accessor(poses.SelectMany(pose => Of(pose[joint].At)), "VEC3", 3);
                        samplers.Add(new JsonObject { ["input"] = times, ["output"] = output, ["interpolation"] = "LINEAR" });
                        channels.Add(new JsonObject { ["sampler"] = samplers.Count - 1, ["target"] = new JsonObject { ["node"] = joint, ["path"] = path } });
                    }
                return (JsonNode)new JsonObject { ["name"] = clip.Key, ["samplers"] = samplers, ["channels"] = channels };
            })]);
        }
        document["scenes"] = new JsonArray(new JsonObject { ["nodes"] = roots });
        document["nodes"] = nodes;
        document["bufferViews"] = views;
        document["accessors"] = accessors;
        document["buffers"] = new JsonArray(new JsonObject { ["byteLength"] = bin.Count });
        byte[] json = Encoding.UTF8.GetBytes(document.ToJsonString());
        int padding = (4 - json.Length % 4) % 4;
        using MemoryStream glb = new();
        using BinaryWriter writer = new(glb);
        writer.Write(0x46546C67u);
        writer.Write(2u);
        writer.Write((uint)(12 + 8 + json.Length + padding + 8 + bin.Count));
        writer.Write((uint)(json.Length + padding));
        writer.Write(0x4E4F534Au);
        writer.Write(json);
        for (int i = 0; i < padding; i++) writer.Write((byte)' ');
        writer.Write((uint)bin.Count);
        writer.Write(0x004E4942u);
        writer.Write([.. bin]);
        writer.Flush();
        return glb.ToArray();
    }

    private static Matrix4x4 Inverse(Matrix4x4 matrix) => Matrix4x4.Invert(matrix, out Matrix4x4 inverse) ? inverse : throw new InvalidOperationException("a joint's placement has no inverse");

    private static (Quaternion, Vector3) Split(Matrix4x4 matrix) => Matrix4x4.Decompose(matrix, out _, out Quaternion turn, out Vector3 at) ? (turn, at) : throw new InvalidOperationException("a joint's placement is no turn and move");
}
