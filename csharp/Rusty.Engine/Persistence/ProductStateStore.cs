using System.Buffers;

namespace Rusty.Engine.Persistence;

/// <summary>
/// Product-owned meaning for one durable state value: the current shape, encoded and decoded
/// as-is. The Engine never inspects these bytes and assigns them no schema number, migration
/// path, or compatibility meaning. Changing the shape breaks old saves; that is the product's
/// explicit choice, not a condition the store detects or repairs.
/// </summary>
public interface IProductStateCodec<TState>
{
    void Encode(in TState state, IBufferWriter<byte> destination);

    TState Decode(ReadOnlySpan<byte> payload);
}

public readonly record struct ProductStateLoad<TState>(bool Present, ulong Revision, TState? State);

/// <summary>
/// Managed composition around the generated direct Persistence service. It is
/// intentionally the place where a C# product selects its codec. The constructor
/// receives a relative product scope; the developer host selects the absolute
/// persistence root before product creation. A stored file the Engine cannot read
/// or write throws <see cref="PersistenceStorageException"/> and changes nothing.
/// </summary>
public sealed class ProductStateStore<TState> : IDisposable
{
    private readonly IPersistenceService _persistence;
    private readonly PersistenceStore _store;
    private readonly IProductStateCodec<TState> _codec;

    public ProductStateStore(
        IPersistenceService persistence,
        string scope,
        IProductStateCodec<TState> codec)
    {
        ArgumentNullException.ThrowIfNull(persistence);
        ArgumentException.ThrowIfNullOrWhiteSpace(scope);
        _codec = codec ?? throw new ArgumentNullException(nameof(codec));
        _persistence = persistence;
        _store = PersistenceStorageException.Refuse(() => _persistence.OpenStore(new PersistenceOpenRequest(scope)));
    }

    /// <summary>Returns RevisionConflict with the current stored revision when
    /// the guard does not match; no bytes are written in that case.</summary>
    public PersistenceSaveReceipt Save(
        string key,
        in TState state,
        PersistenceRevisionGuard guard = PersistenceRevisionGuard.Any,
        ulong expectedRevision = 0)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(key);
        var payload = new ArrayBufferWriter<byte>();
        _codec.Encode(in state, payload);
        return PersistenceStorageException.Refuse(() => _persistence.Save(new PersistenceSaveRequest(
            _store,
            key,
            guard,
            expectedRevision,
            payload.WrittenMemory)));
    }

    /// <summary>
    /// Reads and decodes the current shape directly. A missing key reports absent; malformed
    /// bytes fail in the product codec. There is no partial-load success: Decode either
    /// returns the whole value or throws.
    /// </summary>
    public ProductStateLoad<TState> Load(string key)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(key);
        using PersistenceBlob blob = PersistenceStorageException.Refuse(() => _persistence.Load(new PersistenceLoadRequest(_store, key)));
        PersistenceBlobInfo info = _persistence.DescribeBlob(blob);
        if (!info.Present)
        {
            return new ProductStateLoad<TState>(false, 0, default);
        }

        int length = checked((int)info.PayloadLen);
        byte[] payload = new byte[length];
        _persistence.CopyBlob(new PersistenceCopyBlobRequest(blob, payload));
        return new ProductStateLoad<TState>(true, info.Revision, _codec.Decode(payload));
    }

    /// <summary>
    /// Durably removes a key. Deleted reports the removed revision; Missing reports zero.
    /// Guards follow Save: Exact requires an existing matching revision, and Absent
    /// requires no key. A mismatch returns RevisionConflict without removing bytes.
    /// Previously loaded blobs remain readable. Recreating a deleted key starts at revision one.
    /// Storage failures throw <see cref="PersistenceStorageException"/>; after an I/O failure
    /// callers must reload to determine the state.
    /// </summary>
    public PersistenceDeleteReceipt Delete(
        string key,
        PersistenceRevisionGuard guard = PersistenceRevisionGuard.Any,
        ulong expectedRevision = 0)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(key);
        return PersistenceStorageException.Refuse(() => _persistence.Delete(new PersistenceDeleteRequest(_store, key, guard, expectedRevision)));
    }

    public void Dispose() => _store.Dispose();
}
