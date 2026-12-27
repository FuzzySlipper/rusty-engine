using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text;
using Rusty.Engine;

namespace Rusty.Engine.NativeProduct;

// Exercises the generated copy of borrowed results against a hand-written
// native table. Like a Rust service bridge, the fixture keeps only its latest
// result or refusal and poisons and frees it on the next call, so a wrapper
// that returned before copying would read freed memory.
internal static unsafe class Program
{
    private static readonly List<(nint Pointer, nuint Length)> Latest = [];
    private static readonly HashSet<ulong> OwnedFixtures = [];
    private static readonly List<(string Value, byte[] Payload)> ReplacedTags = [];
    private static readonly System.Numerics.Vector3[] StreamPoints = [new(1, 2, 3), new(4, 5, 6)];
    private static readonly Color[] StreamColors = [new(0.25f, 0.5f, 0.75f, 1)];
    private static int _streamsReplaced;
    private static ulong _nextOwned = 1;
    private static int _ownedFixtureDestroyed;

    private static void Main()
    {
        ExerciseRequestMemory();
        ExerciseInputTexts();
        ExerciseAnswersInRoom();
        NativeResultFixtureApi api = new()
        {
            context = null,
            read_items = new NativeReadResultFixtureItems { Pointer = &ReadItems },
            read_owned_fixture = new NativeReadOwnedFixture { Pointer = &ReadOwnedFixture },
            read_invalid_owned_fixture = new NativeReadInvalidOwnedFixture { Pointer = &ReadInvalidOwnedFixture },
            read_optional_owned_fixture = new NativeReadOptionalOwnedFixture { Pointer = &ReadOptionalOwnedFixture },
            replace_tags = new NativeReplaceResultFixtureTags { Pointer = &ReplaceTags },
            replace_streams = new NativeReplaceResultFixtureStreams { Pointer = &ReplaceStreams },
            destroy_owned_fixture = new NativeDestroyOwnedFixture { Pointer = &DestroyOwnedFixture },
        };
        ResultFixtureServiceImplementation service = new(api);

        OwnedFixtureInfo requiredOwned = service.ReadOwnedFixture();
        Require(requiredOwned.Handle.Handle.Value != 0 && requiredOwned.Revision == 41 && requiredOwned.Label == "owned", "required owned output field was not retained");
        requiredOwned.Handle.Dispose();
        Require(_ownedFixtureDestroyed == 1 && OwnedFixtures.Count == 0, "required owned output field was not released exactly once");

        try
        {
            service.ReadInvalidOwnedFixture();
            throw new InvalidOperationException("owned output conversion did not reject an invalid inline label");
        }
        catch (InvalidOperationException error) when (error.Message.Contains("Inline animation feedback text", StringComparison.Ordinal))
        {
        }
        Require(_ownedFixtureDestroyed == 2 && OwnedFixtures.Count == 0, "failed owned output conversion did not release its handle");

        OptionalOwnedFixtureReceipt missingOptional = service.ReadOptionalOwnedFixture(0);
        Require(missingOptional.Handle is null && missingOptional.AdmittedCount == 0, "zero optional owned field was not preserved as null");
        OptionalOwnedFixtureReceipt admittedOptional = service.ReadOptionalOwnedFixture(1);
        Require(admittedOptional.Handle is not null && admittedOptional.AdmittedCount == 1, "optional owned output field was not retained");
        OwnedFixture admittedHandle = admittedOptional.Handle ?? throw new InvalidOperationException("admitted optional handle was absent");
        admittedHandle.Dispose();
        Require(_ownedFixtureDestroyed == 3 && OwnedFixtures.Count == 0, "optional owned output field was not released exactly once");

        byte[] payload = [0x00, 0xC3, 0xA9, 0xFF];
        service.ReplaceTags(new ReplaceResultFixtureTagsRequest(new ResultFixtureTag[] {
            new ResultFixtureTag("café", payload),
            new ResultFixtureTag(string.Empty, ReadOnlyMemory<byte>.Empty),
        }));
        payload[0] = 0x7F;
        Require(ReplacedTags.Count == 2, "borrowed tag input count was not delivered");
        Require(ReplacedTags[0].Value == "café" && ReplacedTags[0].Payload.SequenceEqual(new byte[] { 0x00, 0xC3, 0xA9, 0xFF }), "non-ASCII UTF-8 and byte input were not copied synchronously");
        Require(ReplacedTags[1].Value == string.Empty && ReplacedTags[1].Payload.Length == 0, "empty borrowed UTF-8 and bytes were not delivered");

        service.ReplaceStreams(new ReplaceResultFixtureStreamsRequest(StreamPoints, StreamColors, ReadOnlyMemory<uint>.Empty));
        Require(_streamsReplaced == 1, "same-layout streams were not passed to native as the caller's memory");

        ResultFixtureItemResult empty = service.ReadItems(new ResultFixtureRequest(0));
        Require(empty.Entries.IsEmpty, "empty result did not become an empty managed collection");
        Require(empty.Observations.IsEmpty, "empty secondary result collection did not become an empty managed collection");
        Require(empty.Total == 0 && !empty.Truncated && empty.Completeness == ResultFixtureCompleteness.Complete && empty.Revision == 10 && empty.ContentHash == 0 && empty.Anchor == new System.Numerics.Vector2(1, 2), "empty result metadata was not copied");

        ResultFixtureItemResult copied = service.ReadItems(new ResultFixtureRequest(1));
        // The next call poisons and frees the fixture's storage for `copied`.
        _ = service.ReadItems(new ResultFixtureRequest(0));
        Require(copied.Entries.Length == 1, "one-element result was not copied");
        Require(copied.Observations.Length == 2, "secondary result collection was not copied");
        Require(copied.Weights.Span.SequenceEqual([0.25f, -1.5f]) && empty.Weights.IsEmpty, "a result's numbers were not copied");
        Require(copied.Total == 3 && copied.Truncated && copied.Completeness == ResultFixtureCompleteness.Truncated && copied.Revision == 11 && copied.ContentHash == 0xC0FFEE && copied.Anchor == new System.Numerics.Vector2(3, 4), "collection result metadata was not copied");
        ResultFixtureItem item = copied.Entries.Span[0];
        Require(item.Label == "café" && item.Ordinal == 7, "non-ASCII nested UTF-8 was not copied");
        Require(item.Payload.Span.SequenceEqual(new byte[] { 0x00, 0xC3, 0xA9, 0xFF }), "nested bytes were not copied");
        Require(copied.Observations.Span[0] == new ResultFixtureObservation(21, 3) && copied.Observations.Span[1] == new ResultFixtureObservation(34, 5), "secondary collection values were not copied");

        try
        {
            service.ReadItems(new ResultFixtureRequest(2));
            throw new InvalidOperationException("rich diagnostic failure did not throw");
        }
        catch (EngineCallException error)
        {
            Require(error.Service == "ResultFixture" && error.Operation == "ReadItems" && error.Status == 0, "generated operation identity was not used");
            Require(error.Diagnostics.Length == 1, "owner diagnostic was not copied");
            Require(error.Message.Contains("FIXTURE_DENIED: fixture rejected request", StringComparison.Ordinal), "exception message lost the native reason");
            EngineDiagnostic diagnostic = error.Diagnostics.Span[0];
            Require(diagnostic.Code == "FIXTURE_DENIED" && diagnostic.Message == "fixture rejected request" && diagnostic.Source == "fixture", "owner diagnostic fields were not copied");
        }

        try
        {
            service.ReadItems(new ResultFixtureRequest(3));
            throw new InvalidOperationException("invalid UTF-8 diagnostic did not fail copying");
        }
        catch (DecoderFallbackException)
        {
        }
        Console.WriteLine("BINDING_GENERATOR_RESULT_FIXTURE_PASSED");
    }

    // No two live calls share request memory, whichever thread they run on, and nothing a call wrote moves
    // when its request outgrows the block it began in.
    private static void ExerciseRequestMemory()
    {
        const int OuterCount = 100;
        const int NestedCount = 100_000;
        PinCounter pinned = new([1, 2, 3]);
        for (int pass = 0; pass < 3; pass++)
        {
            using NativeRequestMemory outer = NativeRequestMemory.Enter();
            Require(outer.Take<ulong>(0) is null && outer.Bytes(default).bytes is null && outer.Utf8("").len == 0, "an empty stream took memory");
            outer.Take<byte>(3);
            ulong* values = outer.Take<ulong>(OuterCount);
            Require((nuint)values % sizeof(ulong) == 0, "a stream was not aligned for its elements");
            NativeUtf8Slice text = outer.Utf8("café");
            Fill(values, OuterCount, 1);
            for (int call = 0; call < 2; call++)
            {
                using NativeRequestMemory nested = NativeRequestMemory.Enter();
                Fill(nested.Take<ulong>(OuterCount), OuterCount, 2);
                Fill(nested.Take<ulong>(NestedCount), NestedCount, 3);
                nested.Bytes(pinned.Memory);
                Require(pinned.Live == 1, "a request did not pin the caller's memory");
            }
            Require(pinned.Live == 0, "a request left the caller's memory pinned");
            Fill(outer.Take<ulong>(OuterCount), OuterCount, 4);
            nint other = 0;
            Thread thread = new(() =>
            {
                using NativeRequestMemory elsewhere = NativeRequestMemory.Enter();
                ulong* theirs = elsewhere.Take<ulong>(OuterCount);
                Fill(theirs, OuterCount, 5);
                other = (nint)theirs;
            });
            thread.Start();
            thread.Join();
            Require(other != (nint)values, "two threads shared request memory");
            Require(Holds(values, OuterCount, 1) && NativeConversions.CopyUtf8(text) == "café", "a later request wrote over a live one");
        }
    }

    // A name an earlier event carried is handed out again, wherever native memory holds it this time.
    private static void ExerciseInputTexts()
    {
        InputTexts texts = new();
        byte* first = stackalloc byte[] { 1, 2, 3 };
        byte* again = stackalloc byte[] { 1, 2, 3 };
        ReadOnlyMemory<byte> kept = texts.Copy(first, 3);
        *first = 9;
        Require(kept.Span.SequenceEqual(new byte[] { 1, 2, 3 }) && texts.Copy(first, 3).Span[0] == 9 && texts.Copy(null, 0).IsEmpty,
            "an input name was not copied out of native memory");
        texts.Copy(again, 3);
        long before = GC.GetAllocatedBytesForCurrentThread();
        ReadOnlyMemory<byte> repeated = texts.Copy(again, 3);
        Require(GC.GetAllocatedBytesForCurrentThread() == before && repeated.Equals(kept), "a repeated input name was copied again");
    }

    // Answers in the caller's memory, names included: a name read once makes no new memory when it comes round again.
    private static void ExerciseAnswersInRoom()
    {
        const int WarmUpCalls = 8;
        const int MeasuredCalls = 200;
        PartsRigsServiceImplementation service = new(new() { context = null, read_events = new NativeReadPartsRigEvents { Pointer = &ReadPartsRigEvents } });
        PartsRigEvent[] expected = [.. EventNames.Select((name, index) => new PartsRigEvent((ulong)index, name))];
        PartsRigEvent[] room = new PartsRigEvent[EventNames.Length + 1];
        Require(service.ReadEvents().Span.SequenceEqual(expected), "the plain call lost events or their names");
        for (int call = 0; call < WarmUpCalls; call++) service.ReadEvents(room);
        Array.Clear(room);
        long before = GC.GetAllocatedBytesForCurrentThread();
        for (int call = 0; call < MeasuredCalls; call++) service.ReadEvents(room);
        long allocated = GC.GetAllocatedBytesForCurrentThread() - before;
        ReadOnlyMemory<PartsRigEvent> kept = service.ReadEvents(room);
        Require(kept.Span.SequenceEqual(expected) && kept.Span.Overlaps(room), "events did not come in the caller's memory with their names");
        Require(allocated == 0, $"{MeasuredCalls} answers in the caller's memory made {allocated} bytes");
        ReadOnlyMemory<PartsRigEvent> grown = service.ReadEvents(room.AsMemory(0, 1));
        Require(grown.Span.SequenceEqual(expected) && !grown.Span.Overlaps(room), "a list longer than its room was not answered in new memory");
    }

    private static readonly string[] EventNames = ["step", "Schritt, café", "step", "", new('x', 96)];

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static int ReadPartsRigEvents(void* _, NativePartsRigEventResult* result)
    {
        if (_nativeEvents is null)
        {
            _nativeEvents = (NativePartsRigEvent*)NativeMemory.AllocZeroed((nuint)(EventNames.Length * sizeof(NativePartsRigEvent)));
            for (int index = 0; index < EventNames.Length; index++) _nativeEvents[index] = new NativePartsRigEvent { object_id = (ulong)index, name = FeedbackText(EventNames[index]) };
        }
        *result = new NativePartsRigEventResult { events = _nativeEvents, events_len = (nuint)EventNames.Length };
        return 1;
    }

    private static NativePartsRigEvent* _nativeEvents;

    private static void Fill(ulong* values, int count, ulong value) => new Span<ulong>(values, count).Fill(value);

    private static bool Holds(ulong* values, int count, ulong value) => !new ReadOnlySpan<ulong>(values, count).ContainsAnyExcept(value);

    private sealed class PinCounter(byte[] bytes) : System.Buffers.MemoryManager<byte>
    {
        internal int Live { get; private set; }
        public override Span<byte> GetSpan() => bytes;
        public override System.Buffers.MemoryHandle Pin(int elementIndex = 0) { Live++; return new(Unsafe.AsPointer(ref bytes[elementIndex]), default, this); }
        public override void Unpin() => Live--;
        protected override void Dispose(bool disposing) { }
    }

    private static byte* Keep(ReadOnlySpan<byte> source)
    {
        byte* copy = KeepArray<byte>(source.Length);
        source.CopyTo(new Span<byte>(copy, source.Length));
        return copy;
    }

    private static T* KeepArray<T>(int count) where T : unmanaged
    {
        nuint length = (nuint)(Math.Max(count, 1) * sizeof(T));
        T* copy = (T*)NativeMemory.Alloc(length);
        Latest.Add(((nint)copy, length));
        return copy;
    }

    // Poisons and frees the previous result's storage, as a bridge's next
    // call replaces it.
    private static void ReplaceLatest()
    {
        foreach ((nint pointer, nuint length) in Latest)
        {
            NativeMemory.Fill((void*)pointer, length, 0xA5);
            NativeMemory.Free((void*)pointer);
        }
        Latest.Clear();
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static int ReadOwnedFixture(void* _, NativeOwnedFixtureInfo* result)
    {
        if (result is null) return 0;
        ulong handle = _nextOwned++;
        OwnedFixtures.Add(handle);
        *result = new NativeOwnedFixtureInfo
        {
            handle = new NativeOwnedFixtureHandle { value = handle },
            revision = 41,
            label = FeedbackText("owned"),
        };
        return 1;
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static int ReadInvalidOwnedFixture(void* _, NativeOwnedFixtureInfo* result)
    {
        if (result is null) return 0;
        ulong handle = _nextOwned++;
        OwnedFixtures.Add(handle);
        NativeAnimationFeedbackText invalidLabel = default;
        invalidLabel.len = 97;
        *result = new NativeOwnedFixtureInfo
        {
            handle = new NativeOwnedFixtureHandle { value = handle },
            revision = 42,
            label = invalidLabel,
        };
        return 1;
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static int ReadOptionalOwnedFixture(void* _, uint admitted, NativeOptionalOwnedFixtureReceipt* result)
    {
        if (result is null || admitted > 1) return 0;
        if (admitted == 0)
        {
            *result = new NativeOptionalOwnedFixtureReceipt { admitted_count = 0 };
            return 1;
        }
        ulong handle = _nextOwned++;
        OwnedFixtures.Add(handle);
        *result = new NativeOptionalOwnedFixtureReceipt
        {
            handle = new NativeOwnedFixtureHandle { value = handle },
            admitted_count = 1,
        };
        return 1;
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static int ReplaceTags(void* _, NativeReplaceResultFixtureTagsRequest* request)
    {
        if (request is null || request->tags_len != 2 || request->tags is null) return 0;
        ReplacedTags.Clear();
        for (int index = 0; index < checked((int)request->tags_len); index++)
        {
            NativeResultFixtureTag tag = request->tags[index];
            if ((tag.value.len != 0 && tag.value.bytes is null) || (tag.payload.len != 0 && tag.payload.bytes is null)) return 0;
            string value = tag.value.len == 0 ? string.Empty : new UTF8Encoding(false, true).GetString(new ReadOnlySpan<byte>(tag.value.bytes, checked((int)tag.value.len)));
            byte[] payload = tag.payload.len == 0 ? [] : new ReadOnlySpan<byte>(tag.payload.bytes, checked((int)tag.payload.len)).ToArray();
            ReplacedTags.Add((value, payload));
        }
        return 1;
    }

    // Streams whose safe elements have the native layout arrive as the caller's own pinned arrays.
    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static int ReplaceStreams(void* _, NativeReplaceResultFixtureStreamsRequest* request)
    {
        if (request is null) return 0;
        bool points = request->points_len == 2 && request->points == Unsafe.AsPointer(ref StreamPoints[0])
            && request->points[1].x == 4 && request->points[1].y == 5 && request->points[1].z == 6;
        bool colors = request->colors_len == 1 && request->colors == Unsafe.AsPointer(ref StreamColors[0])
            && request->colors[0].r == 0.25f && request->colors[0].g == 0.5f && request->colors[0].b == 0.75f && request->colors[0].a == 1;
        bool indices = request->indices_len == 0 && request->indices is null;
        if (points && colors && indices) _streamsReplaced++;
        return 1;
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static int ReadItems(void* _, NativeResultFixtureRequest request, NativeResultFixtureItemResult* result, NativeOperationErrorReceipt* error)
    {
        if (result is null || error is null) return 0;
        ReplaceLatest();
        *error = default;
        if (request.include_item is 2 or 3)
        {
            byte[] codeSource = request.include_item == 3 ? [0xFF] : Encoding.UTF8.GetBytes("FIXTURE_DENIED");
            byte[] messageSource = Encoding.UTF8.GetBytes("fixture rejected request");
            byte[] sourceSource = Encoding.UTF8.GetBytes("fixture");
            NativeEngineDiagnostic* diagnostics = KeepArray<NativeEngineDiagnostic>(1);
            *diagnostics = new NativeEngineDiagnostic
            {
                code = new NativeUtf8Slice { bytes = Keep(codeSource), len = (nuint)codeSource.Length },
                message = new NativeUtf8Slice { bytes = Keep(messageSource), len = (nuint)messageSource.Length },
                source = new NativeUtf8Slice { bytes = Keep(sourceSource), len = (nuint)sourceSource.Length },
            };
            *error = new NativeOperationErrorReceipt { diagnostics = diagnostics, diagnostics_len = 1 };
            return 0;
        }
        if (request.include_item == 0)
        {
            *result = new NativeResultFixtureItemResult
            {
                entries = null,
                entries_len = 0,
                total = 0,
                truncated = 0,
                completeness = NativeResultFixtureCompleteness.NativeResultFixtureCompleteness_Complete,
                revision = 10,
                content_hash = 0,
                anchor = new NativeVec2 { x = 1, y = 2 },
            };
            return 1;
        }

        byte[] labelSource = Encoding.UTF8.GetBytes("café");
        byte[] payloadSource = [0x00, 0xC3, 0xA9, 0xFF];
        NativeResultFixtureItem* entries = KeepArray<NativeResultFixtureItem>(1);
        NativeResultFixtureObservation* observations = KeepArray<NativeResultFixtureObservation>(2);
        *entries = new NativeResultFixtureItem
        {
            label = new NativeUtf8Slice { bytes = Keep(labelSource), len = (nuint)labelSource.Length },
            payload = new NativeByteSlice { bytes = Keep(payloadSource), len = (nuint)payloadSource.Length },
            ordinal = 7,
        };
        float* weights = KeepArray<float>(2);
        weights[0] = 0.25f;
        weights[1] = -1.5f;
        observations[0] = new NativeResultFixtureObservation { revision = 21, kind = 3 };
        observations[1] = new NativeResultFixtureObservation { revision = 34, kind = 5 };
        *result = new NativeResultFixtureItemResult
        {
            entries = entries,
            entries_len = 1,
            observations = observations,
            observations_len = 2,
            weights = weights,
            weights_len = 2,
            total = 3,
            truncated = 1,
            completeness = NativeResultFixtureCompleteness.NativeResultFixtureCompleteness_Truncated,
            revision = 11,
            content_hash = 0xC0FFEE,
            anchor = new NativeVec2 { x = 3, y = 4 },
        };
        return 1;
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static int DestroyOwnedFixture(void* _, NativeOwnedFixtureHandle handle)
    {
        if (!OwnedFixtures.Remove(handle.value)) return 0;
        _ownedFixtureDestroyed++;
        return 1;
    }

    private static NativeAnimationFeedbackText FeedbackText(string value)
    {
        byte[] bytes = Encoding.UTF8.GetBytes(value);
        NativeAnimationFeedbackText result = default;
        result.len = (nuint)bytes.Length;
        bytes.CopyTo(MemoryMarshal.CreateSpan(ref result.bytes.e0, bytes.Length));
        return result;
    }

    private static void Require(bool condition, string message)
    {
        if (!condition) throw new InvalidOperationException(message);
    }
}
