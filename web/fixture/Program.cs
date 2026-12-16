using System.Runtime.InteropServices;
using System.Text;
using Rusty.Engine.NativeProduct;

// What the page's worker runs once: the staged Product goes into the module's
// file system, and the browser driver is told where it is and what binds it.
// The worker then starts the product and drives the driver itself.
internal static unsafe class Program
{
    private const string Driver = "librusty_web_host";
    private const string ProductRoot = "/product";

    [DllImport(Driver, CallingConvention = CallingConvention.Cdecl)]
    private static extern int rusty_web_product(
        delegate* unmanaged[Cdecl]<nint, nint, int> bind, byte* product, nuint productLength);

    // Mono's interpreter calls a native function pointer through a thunk the
    // build makes per signature, and it finds signatures only in P/Invoke
    // declarations. The Engine table has one (pointer, u64, pointer, pointer)
    // call none of the runtime's own P/Invokes covers; this declares it.
    [DllImport(Driver, CallingConvention = CallingConvention.Cdecl)]
    private static extern int rusty_web_signature(nint context, ulong value, nuint* first, nuint* second);

    public static int Main()
    {
        nuint first = 0, second = 0;
        rusty_web_signature(0, 0, &first, &second);
        var assembly = typeof(Program).Assembly;
        foreach (string name in assembly.GetManifestResourceNames())
        {
            string path = Path.Combine(ProductRoot, name);
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            using Stream resource = assembly.GetManifestResourceStream(name)!;
            using FileStream file = File.Create(path);
            resource.CopyTo(file);
        }
        byte[] root = Encoding.UTF8.GetBytes(ProductRoot);
        fixed (byte* bytes = root)
        {
            return rusty_web_product(&ProductExports.BindV1, bytes, (nuint)root.Length) == 1 ? 0 : 1;
        }
    }
}
