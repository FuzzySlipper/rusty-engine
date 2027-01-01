using System.Reflection;
using System.Runtime.ExceptionServices;
using Rusty.Engine;

/// <summary>The Engine's animation service with the instance last made through it kept, so a check reads what arms drew.</summary>
sealed class Watched
{
    public AnimationInstance? Instance { get; private set; }

    /// <summary>The pose last set through it.</summary>
    public AnimationPoseRequest Pose { get; private set; }

    public IAnimationService Over(IAnimationService service)
    {
        IAnimationService proxy = DispatchProxy.Create<IAnimationService, Proxy>();
        ((Proxy)(object)proxy).Set(service, this);
        return proxy;
    }

    public class Proxy : DispatchProxy
    {
        private IAnimationService service = null!;
        private object watched = null!;

        internal void Set(IAnimationService real, object by) => (service, watched) = (real, by);

        protected override object? Invoke(MethodInfo? method, object?[]? args)
        {
            try
            {
                object? result = method!.Invoke(service, args);
                if (result is AnimationInstance made) ((Watched)watched).Instance = made;
                if (args is [AnimationPoseRequest pose]) ((Watched)watched).Pose = pose;
                return result;
            }
            catch (TargetInvocationException thrown) when (thrown.InnerException is { } inner)
            {
                ExceptionDispatchInfo.Throw(inner);
                throw;
            }
        }
    }
}
