using Rusty.Engine.Allocation.Example;
using Rusty.Engine.Testing;

// What the SDK allocates on the managed heap for one call, against the Engine's own services, once the
// first calls have grown its buffers. A call may allocate what it returns and nothing else.
using EngineTestHost host = EngineTestHost.Create();
host.Call(UiAllocations.Measure);
host.Call(CallAllocations.PublishChanges);
host.Call(CallAllocations.CastRay);
host.Call(CallAllocations.EvaluateNavigationWaypoint);
host.Call(CallAllocations.StepCrowd);
host.Call(CallAllocations.StepAndRead);
host.Call(CallAllocations.AnswerInRoom);
CallAllocations.AnswerFromOwnService();
host.Call(CallAllocations.PublishOverlaySet);
host.Call(CallTimings.Listen);
host.Call(CallTimings.AnswerSurvives);
host.Call(CallTimings.TwoGames);
