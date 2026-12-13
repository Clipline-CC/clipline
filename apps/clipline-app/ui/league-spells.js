// Q/W/E/R image basenames keyed by normalized champion name (Data Dragon 16.13.1).
const LeagueSpells = (() => {
  const map = {
    aurelionsol:"AurelionSol", drmundo:"DrMundo", fiddlesticks:"FiddleSticks", ksante:"KSante",
    nunuwillump:"Nunu", reksai:"RekSai", renataglasc:"Renata", xinzhao:"XinZhao",
    alistar:["Pulverize","Headbutt","AlistarE","FerociousHowl"],
    amumu:["BandageToss","AuraofDespair","Tantrum","CurseoftheSadMummy"],
    anivia:["FlashFrost","Crystallize","Frostbite","GlacialStorm"],
    aphelios:["ApheliosQ_ClientTooltipWrapper","ApheliosW","ApheliosE_ClientTooltipWrapper","ApheliosR"],
    ashe:["AsheQ","Volley","AsheSpiritOfTheHawk","EnchantedCrystalArrow"],
    azir:["AzirQWrapper","AzirW","AzirEWrapper","AzirR"],
    blitzcrank:["RocketGrab","Overdrive","PowerFist","StaticField"],
    braum:["BraumQ","BraumW","BraumE","BraumRWrapper"],
    chogath:["Rupture","FeralScream","VorpalSpikes","Feast"],
    corki:["PhosphorusBomb","CarpetBomb","GGun","MissileBarrage"],
    darius:["DariusCleave","DariusNoxianTacticsONH","DariusAxeGrabCone","DariusExecute"],
    diana:["DianaQ","DianaOrbs","DianaTeleport","DianaR"],
    draven:["DravenSpinning","DravenFury","DravenDoubleShot","DravenRCast"],
    elise:["EliseHumanQ","EliseHumanW","EliseHumanE","EliseR"],
    gangplank:["GangplankQWrapper","GangplankW","GangplankE","GangplankR"],
    graves:["GravesQLineSpell","GravesSmokeGrenade","GravesMove","GravesChargeShot"],
    hecarim:["HecarimRapidSlash","HecarimW","HecarimRamp","HecarimUlt"],
    janna:["HowlingGale","SowTheWind","EyeOfTheStorm","ReapTheWhirlwind"],
    jarvaniv:["JarvanIVDragonStrike","JarvanIVGoldenAegis","JarvanIVDemacianStandard","JarvanIVCataclysm"],
    jayce:["JayceToTheSkies","JayceStaticField","JayceThunderingBlow","JayceStanceHtG"],
    kalista:["KalistaMysticShot","KalistaW","KalistaExpungeWrapper","KalistaRx"],
    karma:["KarmaQ","KarmaSpiritBind","KarmaSolKimShield","KarmaMantra"],
    karthus:["KarthusLayWasteA1","KarthusWallOfPain","KarthusDefile","KarthusFallenOne"],
    kassadin:["NullLance","NetherBlade","ForcePulse","RiftWalk"],
    katarina:["KatarinaQ","KatarinaW","KatarinaEWrapper","KatarinaR"],
    kennen:["KennenShurikenHurlMissile1","KennenBringTheLight","KennenLightningRush","KennenShurikenStorm"],
    kindred:["KindredQ","KindredW","KindredEWrapper","KindredR"],
    kogmaw:["KogMawQ","KogMawBioArcaneBarrage","KogMawVoidOoze","KogMawLivingArtillery"],
    leesin:["LeeSinQOne","LeeSinWOne","LeeSinEOne","LeeSinR"],
    leona:["LeonaShieldOfDaybreak","LeonaSolarBarrier","LeonaZenithBlade","LeonaSolarFlare"],
    lux:["LuxLightBinding","LuxPrismaticWave","LuxLightStrikeKugel","LuxR"],
    malphite:["SeismicShard","Obduracy","Landslide","UFSlash"],
    masteryi:["AlphaStrike","Meditate","WujuStyle","Highlander"],
    missfortune:["MissFortuneRicochetShot","MissFortuneViciousStrikes","MissFortuneScattershot","MissFortuneBulletTime"],
    monkeyking:["MonkeyKingDoubleAttack","MonkeyKingDecoy","MonkeyKingNimbus","MonkeyKingSpinToWin"],
    naafiri:["NaafiriQ","NaafiriR","NaafiriE","NaafiriW"],
    nautilus:["NautilusAnchorDrag","NautilusPiercingGaze","NautilusSplashZone","NautilusGrandLine"],
    nidalee:["JavelinToss","Bushwhack","PrimalSurge","AspectOfTheCougar"],
    nocturne:["NocturneDuskbringer","NocturneShroudofDarkness","NocturneUnspeakableHorror","NocturneParanoia"],
    olaf:["OlafAxeThrowCast","OlafFrenziedStrikes","OlafRecklessStrike","OlafRagnarok"],
    orianna:["OrianaIzunaCommand","OrianaDissonanceCommand","OrianaRedactCommand","OrianaDetonateCommand"],
    rammus:["PowerBall","DefensiveBallCurl","PuncturingTaunt","Tremors2"],
    rell:["RellQ","RellW_Dismount","RellE","RellR"],
    renekton:["RenektonCleave","RenektonPreExecute","RenektonSliceAndDice","RenektonReignOfTheTyrant"],
    riven:["RivenTriCleave","RivenMartyr","RivenFeint","RivenFengShuiEngine"],
    rumble:["RumbleFlameThrower","RumbleShield","RumbleGrenade","RumbleCarpetBomb"],
    ryze:["RyzeQWrapper","RyzeW","RyzeE","RyzeR"],
    shaco:["Deceive","JackInTheBox","TwoShivPoison","HallucinateFull"],
    singed:["PoisonTrail","MegaAdhesive","Fling","InsanityPotion"],
    tahmkench:["TahmKenchQ","TahmKenchW","TahmKenchE","TahmKenchRWrapper"],
    taliyah:["TaliyahQ","TaliyahWVC","TaliyahE","TaliyahR"],
    thresh:["ThreshQ","ThreshW","ThreshE","ThreshRPenta"],
    trundle:["TrundleTrollSmash","trundledesecrate","TrundleCircle","TrundlePain"],
    tryndamere:["TryndamereQ","TryndamereW","TryndamereE","UndyingRage"],
    twistedfate:["WildCards","PickACard","CardmasterStack","Destiny"],
    twitch:["TwitchHideInShadows","TwitchVenomCask","TwitchExpunge","TwitchFullAutomatic"],
    vayne:["VayneTumble","VayneSilveredBolts","VayneCondemn","VayneInquisition"],
    veigar:["VeigarBalefulStrike","VeigarDarkMatter","VeigarEventHorizon","VeigarR"],
    vladimir:["VladimirQ","VladimirSanguinePool","VladimirE","VladimirHemoplague"],
    wukong:["MonkeyKingDoubleAttack","MonkeyKingDecoy","MonkeyKingNimbus","MonkeyKingSpinToWin"],
    xerath:["XerathArcanopulseChargeUp","XerathArcaneBarrage2","XerathMageSpear","XerathLocusOfPower2"],
    yasuo:["YasuoQ1Wrapper","YasuoW","YasuoE","YasuoR"],
    zilean:["ZileanQ","ZileanW","TimeWarp","ChronoShift"],
  };
  const std = ("aatrox ahri akali akshan ambessa annie aurora bard belveth brand briar caitlyn camille " +
    "cassiopeia ekko evelynn ezreal fiora fizz galio garen gnar gragas gwen heimerdinger hwei illaoi " +
    "irelia ivern jax jhin jinx kaisa kayle kayn khazix kled leblanc lillia lissandra locke lucian " +
    "lulu malzahar maokai mel milio mordekaiser morgana nami nasus neeko nilah nunu ornn pantheon " +
    "poppy pyke qiyana quinn rakan renata rengar samira sejuani senna seraphine sett shen shyvana " +
    "sion sivir skarner smolder sona soraka swain sylas syndra talon taric teemo tristana udyr urgot " +
    "varus velkoz vex vi viego viktor volibear warwick xayah yone yorick yunara yuumi zaahen zac zed " +
    "zeri ziggs zoe zyra ").trim().split(" ");
  for (const k of std) { const c = k[0].toUpperCase() + k.slice(1); map[k] = [c+"Q", c+"W", c+"E", c+"R"]; }
  for (const [k, v] of Object.entries(map)) if (typeof v === "string") map[k] = [v+"Q", v+"W", v+"E", v+"R"];
  return Object.freeze(map);
})();
