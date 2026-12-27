using Rusty.Engine.Testing;

using EngineTestHost host = EngineTestHost.Create();
Places.TwoFarApart(host);
Places.OverlapAndGoBackAndForth(host);
Places.LeftWhileItsGroundIsMade(host);
Places.AboveAndBelow(host);
Ground.IsSaidToBeInOnlyOnceItHolds(host);
Ground.IsThereAtOnce(host);
Ground.IsMadeAgain(host);
Edits.WhileAChunkIsMade(host);
Edits.WhereNoChunkIs(host);
Edits.ByTheProductItself(host);
Edits.WhereAPlaceComesNext(host);
Origin.MovesWhileChunksAreMade(host);
Faults.InTheSampler(host);
Roaming.Run(host);
Console.WriteLine("Ground came round several places, was dug and changed while it was made, and held whoever it was said to hold.");
