using System.Runtime.InteropServices;
using System.Text;
using Rusty.Engine.NativeProduct;

// A product's browser module starts here (`rusty build --web`): the game
// worker has put the page's product.rpak in the module's file system and
// names it, and the browser driver is told where it is and what binds the
// product. The worker then starts the product and drives the driver itself.
internal static unsafe class RustyEngineWebEntry
{
    private const string Driver = "librusty_web_host";

    [DllImport(Driver, CallingConvention = CallingConvention.Cdecl)]
    private static extern int rusty_web_product(
        delegate* unmanaged[Cdecl]<nint, nint, int> bind, byte* product, nuint productLength);

    // Mono calls a native function pointer through a thunk the build makes
    // per signature, and it finds signatures only in P/Invoke declarations.
    // The Engine table has one (pointer, u64, pointer, pointer) call none of
    // the runtime's own P/Invokes covers; this declares it.
    [DllImport(Driver, CallingConvention = CallingConvention.Cdecl)]
    private static extern int rusty_web_signature(nint context, ulong value, nuint* first, nuint* second);

    public static int Main(string[] arguments)
    {
        nuint first = 0, second = 0;
        rusty_web_signature(0, 0, &first, &second);
        byte[] product = Encoding.UTF8.GetBytes(arguments[0]);
        fixed (byte* bytes = product)
        {
            return rusty_web_product(&ProductExports.BindV1, bytes, (nuint)product.Length) == 1 ? 0 : 1;
        }
    }
}
