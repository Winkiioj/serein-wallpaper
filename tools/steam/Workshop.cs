// Serein's Windows-only IPC entry point for SteamRE DepotDownloader (GPL-2.0).
using System;
using System.IO;
using System.Collections;
using System.Collections.Generic;
using System.Linq;
using System.Net;
using System.Net.Http;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using System.Threading.Tasks;
using SteamKit2;
using SteamKit2.Internal;
using QRCoder;

namespace DepotDownloader;

static class Workshop
{
    const uint AppId = 431960;
    static readonly TextWriter Pipe = new StreamWriter(Console.OpenStandardOutput(), new UTF8Encoding(false));
    static readonly object Gate = new();
    static bool probe;
    internal static void Send(object evt)
    {
        lock (Gate) { Pipe.WriteLine(JsonSerializer.Serialize(evt)); Pipe.Flush(); }
    }
    internal static void Fail(string code)
    {
        Send(new {kind="error",code});
        Environment.Exit(1);
    }

    internal static void Qr(string url)
    {
        if (!Uri.TryCreate(url, UriKind.Absolute,out var uri) || uri.Scheme!="https" || uri.Host!="s.team" ||
            !uri.AbsolutePath.StartsWith("/q/",StringComparison.Ordinal)) { Fail("challenge"); return; }
        using var generator = new QRCodeGenerator();
        using var qr = generator.CreateQrCode(url,QRCodeGenerator.ECCLevel.M);
        int side = qr.ModuleMatrix.Count;
        if (probe) { Send(new {kind="probe",side}); Environment.Exit(0); }
        var bits = new StringBuilder(side*side);
        foreach (BitArray row in qr.ModuleMatrix) foreach(bool value in row) bits.Append(value?'1':'0');
        Send(new {kind="qr",side,bits=bits.ToString()});
    }

    internal static void ValidatePath(string path)
    {
        if (string.IsNullOrWhiteSpace(path) || path.Length>1024 || path.Contains(':') || Path.IsPathRooted(path))
            throw new InvalidDataException();
        foreach (var part in path.TrimEnd('\\','/').Split('\\','/')) {
            if (part.Length==0 || part.EndsWith('.') || part.EndsWith(' ') ||
                part.Equals(".DepotDownloader",StringComparison.OrdinalIgnoreCase) ||
                part.IndexOfAny(Path.GetInvalidFileNameChars())>=0) throw new InvalidDataException();
            var stem = part.Split('.')[0].TrimEnd().ToUpperInvariant();
            if (stem is "CON" or "AUX" or "NUL" or "PRN" or "CONOUT$" or "CONIN$" ||
                (stem.Length==4 && (stem.StartsWith("COM") || stem.StartsWith("LPT")) && char.IsDigit(stem[3])))
                throw new InvalidDataException();
        }
    }
    internal static void ValidateManifest(DepotManifest manifest)
    {
        if (manifest.Files is not { Count: >0 and <=65536 }) throw new InvalidDataException();
        var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        foreach (var file in manifest.Files) {
            ValidatePath(file.FileName);
            if (!seen.Add(file.FileName.Replace('/','\\').TrimEnd('\\')) ||
                !string.IsNullOrEmpty(file.LinkTarget)) throw new InvalidDataException();
        }
        if (!seen.Contains("project.json")) Fail("unsupported");
    }

    static bool Allowed(PublishedFileDetails f) => f != null && f.consumer_appid==AppId &&
        !f.banned && f.file_type==0 && f.result==1 &&
        !f.tags.Any(t=>t.tag is "Mature" or "Application") && MediaType(f)!="";
    static string MediaType(PublishedFileDetails f) =>
        f.tags.Select(t=>t.tag).FirstOrDefault(t=> t is "Video" or "Scene" or "Web" or "Image") ?? "";
    const string Cache = "previews";
    const string CatalogCache = "catalog";
    static string Filename(PublishedFileDetails f) => Path.Combine(Cache,$"{f.publishedfileid}-{f.time_updated}.img");
    static bool ImageHost(Uri uri) => uri.Scheme=="https" && uri.IsDefaultPort &&
        string.IsNullOrEmpty(uri.UserInfo) && (uri.Host.EndsWith(".steamusercontent.com",StringComparison.Ordinal)
            || uri.Host.EndsWith(".steamstatic.com",StringComparison.Ordinal)
            || uri.Host.EndsWith(".steamuserimages-a.akamaihd.net",StringComparison.Ordinal)
            || uri.Host=="steamuserimages-a.akamaihd.net");
    static async Task Preview(HttpClient client,PublishedFileDetails file,bool refresh=false)
    {
        var path=Filename(file);
        if (refresh || !File.Exists(path)) {
            var url=file.preview_url;
            if (url?.StartsWith("http://",StringComparison.Ordinal)==true) url="https://"+url[7..];
            if (!Uri.TryCreate(url,UriKind.Absolute,out var uri) || !ImageHost(uri)) return;
            try {
                using var response=await client.GetAsync(uri,HttpCompletionOption.ResponseHeadersRead);
                if (!response.IsSuccessStatusCode || response.Content.Headers.ContentLength>6*1024*1024) return;
                using var cancel=new System.Threading.CancellationTokenSource(TimeSpan.FromSeconds(12));
                await response.Content.LoadIntoBufferAsync(6*1024*1024,cancel.Token);
                var data=await response.Content.ReadAsByteArrayAsync(cancel.Token);
                if (data.Length<12 || !(data[0]==0xff && data[1]==0xd8 || data[0]==137 && data[1]==80 ||
                    data[0]=='G' && data[1]=='I' || data[0]=='R' && data[1]=='I')) return;
                var partial=path+$".{Environment.ProcessId}.part";
                try {
                    await File.WriteAllBytesAsync(partial,data);
                    File.Move(partial,path,true);
                } finally {
                    if(File.Exists(partial)) File.Delete(partial);
                }
            } catch (Exception ex) when (ex is HttpRequestException or OperationCanceledException or IOException) {return;}
        }
        Send(new {kind="image", id=file.publishedfileid, updated=file.time_updated});
    }
    static void TrimCache(HashSet<string> keep)
    {
        const long budget=96*1024*1024;
        var files=new DirectoryInfo(Cache).EnumerateFiles().ToArray();
        long sum=files.Where(f=>keep.Contains(f.Name)).Sum(f=>f.Length);
        foreach(var f in files.OrderByDescending(f=>f.LastWriteTimeUtc)) {
            if (f.Extension == ".part") {
                if (DateTime.UtcNow - f.LastWriteTimeUtc > TimeSpan.FromHours(1)) {
                    try {f.Delete();} catch(IOException) {}
                }
                continue;
            }
            if (f.Extension != ".img" || keep.Contains(f.Name)) continue;
            if(sum+f.Length>budget) {
                try { f.Delete(); } catch(IOException) {}
            } else sum+=f.Length;
        }
    }

    static string CatalogFile(JsonElement request) => Path.Combine(CatalogCache,
        Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes("v2:"+request.GetRawText())))+".json");

    static void ReplayCatalog(string path)
    {
        try {
            var file=new FileInfo(path);
            if (!file.Exists || file.Length>64*1024 || DateTime.UtcNow-file.LastWriteTimeUtc>TimeSpan.FromHours(12)) return;
            if (JsonNode.Parse(File.ReadAllText(path)) is JsonObject cached &&
                cached["kind"]?.GetValue<string>()=="list" && cached["items"] is JsonArray) {
                cached["cached"]=true;
                Send(cached);
            }
        } catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or JsonException or InvalidOperationException) {}
    }

    static void SaveCatalog(string path, object listing)
    {
        var partial=path+$".{Environment.ProcessId}.part";
        try {
            Directory.CreateDirectory(CatalogCache);
            File.WriteAllText(partial,JsonSerializer.Serialize(listing));
            File.Move(partial,path,true);
            var files=new DirectoryInfo(CatalogCache).EnumerateFiles("*.json")
                .OrderByDescending(f=>f.LastWriteTimeUtc).ToArray();
            foreach(var old in files.Where((f,i)=>i>=36 || DateTime.UtcNow-f.LastWriteTimeUtc>TimeSpan.FromHours(12))) old.Delete();
            foreach(var old in new DirectoryInfo(CatalogCache).EnumerateFiles("*.part")
                .Where(f=>DateTime.UtcNow-f.LastWriteTimeUtc>TimeSpan.FromHours(1))) old.Delete();
        } catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) {}
        finally {
            try {if (File.Exists(partial)) File.Delete(partial);}
            catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) {}
        }
    }
    static readonly HashSet<string> BrowseTags = new(StringComparer.OrdinalIgnoreCase) {
        "Scene", "Video", "Web", "Landscape", "Anime", "Game", "Nature", "Abstract", "Pixel art", "Relaxing",
        "1920 x 1080", "2560 x 1440", "3840 x 2160", "Portrait 1080 x 1920", "Portrait 2160 x 3840",
        "Dual 3840 x 1080", "Everyone", "Approved"
    };
    static string[] RequiredTags(JsonElement request)
    {
        if (!request.TryGetProperty("tags", out var tags) || tags.ValueKind != JsonValueKind.Array)
            return request.TryGetProperty("filter", out var old) && old.GetString() is "Scene" or "Web" or "Video"
                ? [old.GetString()] : [];
        return tags.EnumerateArray().Take(8).Select(tag => tag.GetString() ?? "")
            .Where(BrowseTags.Contains).Distinct(StringComparer.OrdinalIgnoreCase).ToArray();
    }
    static string Resolution(PublishedFileDetails file) =>
        file.tags.Select(tag => tag.tag).FirstOrDefault(tag =>
            tag.Contains(" x ", StringComparison.Ordinal) && tag.Length <= 40) ?? "";

    const uint LastPage = 1000;
    readonly record struct Position(uint Page,int Offset);

    static async Task<(List<PublishedFileDetails> Files,uint Total,Position? Next)> CollectPage(
        Position initial,int capacity,int batchSize,Func<uint,Task<(IReadOnlyList<PublishedFileDetails> Items,uint Total)>> load)
    {
        var files=new List<PublishedFileDetails>(capacity);
        var seen=new HashSet<ulong>();
        uint total=0;
        uint rawPage=initial.Page;
        int offset=initial.Offset;
        // Fill ordinary gaps, while bounding extra requests if the catalog has gone sparse.
        for (int attempt=0; attempt<5 && rawPage<=LastPage; ++attempt) {
            var raw=await load(rawPage);
            total=raw.Total;
            bool hasMore=rawPage<LastPage && rawPage*(uint)batchSize<total;
            for (int i=offset;i<raw.Items.Count;++i) {
                var item=raw.Items[i];
                if (!Allowed(item) || !seen.Add(item.publishedfileid)) continue;
                files.Add(item);
                if (files.Count!=capacity) continue;
                Position? next=i+1<raw.Items.Count?new Position(rawPage,i+1):
                    hasMore?new Position(rawPage+1,0):null;
                return (files,total,next);
            }
            if (!hasMore) return (files,total,null);
            ++rawPage;
            offset=0;
        }
        return (files,total,rawPage<=LastPage?new Position(rawPage,0):null);
    }

    static HttpClient CoverClient() =>
        new(new HttpClientHandler {AllowAutoRedirect=false, UseCookies=false}) {Timeout=TimeSpan.FromSeconds(10)};

    static async Task<PublishedFileDetails> Details(ulong id)
    {
        var get=new CPublishedFile_GetDetails_Request {appid=AppId,includetags=true};
        get.publishedfileids.Add(id);
        var result=await ContentDownloader.steam3.steamPublishedFile.GetDetails(get);
        if (result.Result!=EResult.OK) Fail("query");
        return result.Body.publishedfiledetails.FirstOrDefault(Allowed);
    }
    static async Task Cover(ulong id)
    {
        var file=await Details(id);
        if (file==null) Fail("unsupported");
        Directory.CreateDirectory(Cache);
        using var client=CoverClient();
        await Preview(client,file,true);
    }

    static async Task Browse(JsonElement req,string cacheFile)
    {
        var api=ContentDownloader.steam3.steamPublishedFile;
        uint page=Math.Clamp(req.GetProperty("page").GetUInt32(),1u,LastPage);
        int pageSize=req.TryGetProperty("page_size",out var size)?Math.Clamp(size.GetInt32(),6,24):12;
        int batchSize=pageSize*2;
        string search=req.GetProperty("query").GetString().Trim();
        if (search.Length>240) Fail("query");
        string[] tags=RequiredTags(req);
        var files=new List<PublishedFileDetails>();
        uint total=0;
        Position? next=null;
        if (ulong.TryParse(search,out ulong id) && id>0) {
            var file=await Details(id);
            if (file!=null && tags.All(tag=>file.tags.Any(t=>StringComparer.OrdinalIgnoreCase.Equals(t.tag,tag)))) {
                total=1;
                if (page==1) files.Add(file);
            }
        } else {
            var at=req.TryGetProperty("start",out var start) && start.ValueKind==JsonValueKind.Object
                ?new Position(Math.Clamp(start.GetProperty("page").GetUInt32(),1u,LastPage),
                    Math.Clamp(start.GetProperty("offset").GetInt32(),0,batchSize-1))
                :new Position((page-1)/2+1,(int)((page-1)%2)*pageSize);
            (files,total,next)=await CollectPage(at,pageSize,batchSize,async rawPage=>{
                var q=new CPublishedFile_QueryFiles_Request {
                    appid=AppId,query_type=req.GetProperty("sort").GetUInt32(),page=rawPage,numperpage=(uint)batchSize,
                    return_tags=true,return_details=true,language=6,search_text=search,filetype=0,days=7
                };
                q.match_all_tags=true;
                q.requiredtags.AddRange(tags);
                q.excludedtags.AddRange(["Mature","Application"]);
                if (!tags.Any(tag=>tag is "Scene" or "Video" or "Web")) {
                    var media=new CPublishedFile_QueryFiles_Request.TagGroup();
                    media.tags.AddRange(["Scene","Web","Video","Image"]);
                    q.taggroups.Add(media);
                }
                var result=await api.QueryFiles(q);
                if (result.Result!=EResult.OK) Fail(result.Result==EResult.AccessDenied?"login":"query");
                return (result.Body.publishedfiledetails,result.Body.total);
            });
        }
        // A short terminal page establishes the visible end even if Steam counted hidden entries.
        if (next==null && files.Count>0) total=Math.Min(total,(page-1)*(uint)pageSize+(uint)files.Count);
        var listing=new {kind="list",total,next=next is {} p ? new {page=p.Page,offset=p.Offset}:null,items=files.Select(f=>new {
            id=f.publishedfileid,title=f.title??"",media=MediaType(f),bytes=f.file_size,updated=f.time_updated,
            subs=f.subscriptions,resolution=Resolution(f)
        }).ToArray()};
        Send(listing);
        SaveCatalog(cacheFile,listing);
        Directory.CreateDirectory(Cache);
        using var client=CoverClient();
        await Parallel.ForEachAsync(files,new ParallelOptions{MaxDegreeOfParallelism=3},async (f,_)=>await Preview(client,f));
        TrimCache(files.Select(f=>Path.GetFileName(Filename(f))).ToHashSet());
    }

    static async Task<HashSet<ulong>> Subscriptions()
    {
        var session = ContentDownloader.steam3;
        var owner = session.steamClient.SteamID ?? throw new InvalidDataException();
        var ids = new HashSet<ulong>();
        const uint count = 50;
        for (uint page = 1; page <= 100; ++page) {
            var req = new CPublishedFile_GetUserFiles_Request {
                steamid = owner.ConvertToUInt64(), appid = AppId, type = "mysubscriptions",
                page = page, numperpage = count, return_vote_data = false, return_tags = false
            };
            var result = await session.steamPublishedFile.GetUserFiles(req);
            if (result.Result != EResult.OK) Fail(result.Result == EResult.AccessDenied ? "login" : "query");
            foreach (var file in result.Body.publishedfiledetails) {
                if (file.publishedfileid != 0 && file.consumer_appid == AppId) ids.Add(file.publishedfileid);
            }
            if (result.Body.publishedfiledetails.Count == 0 || page * count >= result.Body.total) return ids;
        }
        Fail("query");
        return ids;
    }
    static async Task ChangeSubscription(ulong id, bool subscribe)
    {
        if (id == 0) Fail("unsupported");
        var api = ContentDownloader.steam3.steamPublishedFile;
        var detail = new CPublishedFile_GetDetails_Request { appid = AppId, includetags = true };
        detail.publishedfileids.Add(id);
        var found = await api.GetDetails(detail);
        var file = found.Body.publishedfiledetails.FirstOrDefault();
        if (found.Result != EResult.OK || file == null || file.consumer_appid != AppId ||
            file.publishedfileid != id || (subscribe && !Allowed(file))) Fail("unsupported");
        EResult result;
        if (subscribe) {
            var response = await api.Subscribe(new CPublishedFile_Subscribe_Request {
                appid = (int)AppId, publishedfileid = id, notify_client = true
            });
            result = response.Result;
        } else {
            var response = await api.Unsubscribe(new CPublishedFile_Unsubscribe_Request {
                appid = (int)AppId, publishedfileid = id, notify_client = true
            });
            result = response.Result;
        }
        if (result != EResult.OK) Fail(result == EResult.AccessDenied ? "login" : "subscription");
        // A successful command must also be reflected by the account's subscription list.
        for (var attempt = 0; attempt < 3; attempt++) {
            var ids = await Subscriptions();
            if (ids.Contains(id) == subscribe) {
                Send(new { kind = "subscriptions", ids });
                return;
            }
            await Task.Delay(800);
        }
        Fail("subscription");
    }

    // Keep projects, video containers and packed Scene resources intact. Skip standalone
    // sound files when populating a new independent copy from a Steam manifest.
    static readonly Regex VisualFiles = new(@"\A(?![\s\S]*\.(?:mp3|wav|flac|aac|opus|m4a|wma|ogg|aiff?)\z)[\s\S]+\z",
        RegexOptions.IgnoreCase | RegexOptions.CultureInvariant);
    static async Task Download(ulong id)
    {
        if (id==0) Fail("unsupported");
        var session=ContentDownloader.steam3;
        var r=new CPublishedFile_GetDetails_Request {appid=AppId,includetags=true};
        r.publishedfileids.Add(id);
        var reply=await session.steamPublishedFile.GetDetails(r);
        var f=reply.Body.publishedfiledetails.FirstOrDefault();
        if (reply.Result!=EResult.OK || !Allowed(f) || f.publishedfileid!=id || f.hcontent_file==0) Fail("unsupported");
        for(int i=0;session.Licenses==null && i<100;i++) await Task.Delay(100);
        if(session.Licenses==null) Fail("network");
        var stage=Path.GetFullPath(Path.Combine("pending",id.ToString()));
        Directory.CreateDirectory(stage);
        CheckTree(stage);
        ContentDownloader.Config.InstallDirectory=stage;
        ContentDownloader.Config.MaxDownloads=4;
        ContentDownloader.Config.VerifyAll=true;
        ContentDownloader.Config.UsingFileList=true;
        ContentDownloader.Config.FilesToDownload=[];
        ContentDownloader.Config.FilesToDownloadRegex=[VisualFiles];
        Send(new {kind="progress",percent=0});
        await ContentDownloader.DownloadAppAsync(AppId,[(AppId,f.hcontent_file)],ContentDownloader.DEFAULT_BRANCH,null,null,null,false,true);
        if (!File.Exists(Path.Combine(stage,"project.json"))) Fail("incomplete");
    }
    static void CheckTree(string path)
    {
        if ((File.GetAttributes(path)&FileAttributes.ReparsePoint)!=0) throw new InvalidDataException();
        foreach(var child in Directory.EnumerateFileSystemEntries(path)) {
            var attrs=File.GetAttributes(child);
            if ((attrs&FileAttributes.ReparsePoint)!=0) throw new InvalidDataException();
            if ((attrs&FileAttributes.Directory)!=0) CheckTree(child);
        }
    }

    static async Task<bool> CheckPagination()
    {
        PublishedFileDetails Item(ulong id,bool hidden=false) {
            var file=new PublishedFileDetails {publishedfileid=id,consumer_appid=AppId,result=1};
            file.tags.Add(new PublishedFileDetails.Tag {tag=hidden?"Application":"Scene"});
            return file;
        }
        var pages=new PublishedFileDetails[][] {
            [Item(1),Item(2,true),Item(3),Item(4,true),Item(5),Item(6,true)],
            [Item(7),Item(8),Item(9),Item(10),Item(11),Item(12)],
            [Item(13),Item(14),Item(15),Item(16),Item(17),Item(18)]
        };
        Task<(IReadOnlyList<PublishedFileDetails>,uint)> Load(uint page)=>
            Task.FromResult(((IReadOnlyList<PublishedFileDetails>)pages[page-1],18u));
        var first=await CollectPage(new Position(1,0),6,6,Load);
        if (first.Next!=new Position(2,3) ||
            !first.Files.Select(x=>x.publishedfileid).SequenceEqual(new ulong[]{1,3,5,7,8,9})) return false;
        var second=await CollectPage(first.Next.Value,6,6,Load);
        if (second.Next!=new Position(3,3) ||
            !second.Files.Select(x=>x.publishedfileid).SequenceEqual(new ulong[]{10,11,12,13,14,15})) return false;
        var calls=0;
        var merged=await CollectPage(new Position(1,0),6,12,raw=>{
            ++calls;
            return Task.FromResult(((IReadOnlyList<PublishedFileDetails>)pages[0].Concat(pages[1]).ToArray(),18u));
        });
        return calls==1 && merged.Next==new Position(1,9) &&
            merged.Files.Select(x=>x.publishedfileid).SequenceEqual(first.Files.Select(x=>x.publishedfileid));
    }
    static async Task<int> Main()
    {
        Console.SetOut(TextWriter.Null);
        Console.SetError(TextWriter.Null);
        try {
            using var input=new StreamReader(Console.OpenStandardInput(),new UTF8Encoding(false,true));
            using var request=JsonDocument.Parse(input.ReadLine()??"{}");
            var req=request.RootElement;
            var op=req.GetProperty("op").GetString();
            if(op=="check") {
                if (!await CheckPagination()) return 1;
                ValidatePath(@"materials\background.tex");
                foreach(string bad in new[]{"../escape","D:/x","dir/../a","x:stream","aux.dat",".DepotDownloader/x"}) {
                    try {ValidatePath(bad);return 1;} catch(InvalidDataException){}
                }
                if (VisualFiles.IsMatch("audio/theme.MP3") || VisualFiles.IsMatch("audio/ambient.ogg") ||
                    !VisualFiles.IsMatch("video/loop.mp4") || !VisualFiles.IsMatch("scene.pkg")) return 1;
                var test=ProtectedData.Protect([1,2,3],null,DataProtectionScope.CurrentUser);
                if(!ProtectedData.Unprotect(test,null,DataProtectionScope.CurrentUser).SequenceEqual(new byte[]{1,2,3})) return 1;
                Send(new{kind="done"});
                return 0;
            }
            probe=op=="probe";
            bool login=op=="login"||probe;
            bool requiresAccount = op is "download" or "subscriptions" or "subscribe" or "unsubscribe";
            if (!login && op is not ("browse" or "cover") && !requiresAccount) Fail("query");
            string cacheFile=op=="browse"?CatalogFile(req):null;
            if (cacheFile!=null) ReplayCatalog(cacheFile);
            var timed=req.TryGetProperty("measure",out var measure) && measure.ValueKind==JsonValueKind.True;
            var name=requiresAccount?AccountSettingsStore.Restore():null;
            if (requiresAccount && name==null) Fail("login");
            ContentDownloader.Config.UseQrCode=login;
            ContentDownloader.Config.RememberPassword=!probe && (login||name!=null);
            if (!ContentDownloader.InitializeSteam3(name,null)) Fail(AccountSettingsStore.Invalidated?"expired":"network");
            if (timed) Send(new {kind="connected"});
            if (login) AccountSettingsStore.Commit();
            else if (op=="browse") await Browse(req,cacheFile);
            else if (op=="cover") await Cover(req.GetProperty("id").GetUInt64());
            else if (op=="subscriptions") Send(new { kind="subscriptions", ids=await Subscriptions() });
            else if (op=="subscribe" || op=="unsubscribe") await ChangeSubscription(req.GetProperty("id").GetUInt64(), op=="subscribe");
            else await Download(req.GetProperty("id").GetUInt64());
            Send(new {kind="done"});
            return 0;
        } catch (InvalidDataException) { Fail("unsafe"); }
          catch (IOException) { Fail("disk"); }
          catch (ContentDownloaderException) { Fail("unavailable"); }
          catch (Exception) { Fail("network"); }
        return 1;
    }
}
