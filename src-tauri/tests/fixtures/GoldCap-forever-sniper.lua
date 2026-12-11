-- Test fixture: a WoW: Forever save's passport and sniper settings, as the game writes them: no minimum
-- profit is kept until the player changes it.
GoldCapDB = {
["client"] = {
["regionId"] = 3,
["build"] = "1.60.1.70938",
["interface"] = 16001,
},
["settings"] = {
["sniper"] = {
["enabled"] = true,
["maxCapitalShare"] = 0.05,
["maxQuantity"] = 200,
["postDuration"] = 3,
["stopListShown"] = {
[2589] = 1795990000,
["9765"] = 1795980000,
[0] = 1795970000,
[4461] = "soon",
},
},
},
}
