"""Run the installer, settings forms and rollback path against a disposable user profile.
Keep shell registration, Explorer launch and the uninstall registry entry out of the test.
Run after distribution/build.py, which produces the embedded zip and Build.cs.
"""
from pathlib import Path
import tempfile,subprocess,os
csc=Path(os.environ['WINDIR'])/'Microsoft.NET/Framework64/v4.0.30319/csc.exe'
src=Path('distribution/Settings.cs').read_text('utf8')
def change(old,new):
    global src
    assert src.count(old)==1,old
    src=src.replace(old,new)
change('Environment.GetFolderPath(Environment.SpecialFolder.Programs)','Programs')
change('Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory)','Programs')
start=src.index('                using(var key=Registry.CurrentUser.')
end=src.index('            }catch{',start)
src=src[:start]+'''            if(File.Exists(Path.Combine(Programs,"fail.test")))throw new IOException("Test error");
'''+src[end:]
change('Registry.CurrentUser.DeleteSubKey(UninstallKey,false);','')
change('if(MessageBox.Show("恢复文件夹关联并卸载 Arke (YSJ)？个人设置和备份将保留。","Arke",MessageBoxButtons.YesNo)!=DialogResult.Yes)return;','')
change('MessageBox.Show("已卸载。恢复工具、历史备份和用户配置已保留。");','')
change('f.ShowDialog();','''
    f.CreateControl();
    Require(modes.SelectedIndex==Build.Default && modes.Items.Count==Build.Max+1,"initial policy");
    if(upgrading) {
        Require(keep.Checked && !folders.Enabled && !keys.Enabled && history && features=="disk,commands","preserve upgrades");
        keep.Checked=false;
        Require(folders.Enabled && !keys.Enabled,"change association");
        keep.Checked=true;
    }else Require(!history && Catalog.Enabled(features).Count==8,"safe defaults");
    if(Build.Max==2 && setup){
        f.StartPosition=FormStartPosition.Manual;f.Location=new Point(-5000,-5000);f.ShowInTaskbar=false;f.Show();Application.DoEvents();
        string images=Path.Combine(Environment.CurrentDirectory,"target","distribution","test-images");Directory.CreateDirectory(images);
        using(var bmp=new Bitmap(f.Width,f.Height)){
            f.DrawToBitmap(bmp,new Rectangle(Point.Empty,f.Size));bmp.Save(Path.Combine(images,upgrading?"upgrade.png":"setup.png"));
        }
        if(!upgrading){
            var timer=new System.Windows.Forms.Timer{Interval=100};
            timer.Tick+=(s,e)=>{
                if(Application.OpenForms.Count<2)return;
                timer.Stop();
                var box=Application.OpenForms.Cast<Form>().Single(x=>x!=f);
                using(var bmp=new Bitmap(box.Width,box.Height)){
                    box.DrawToBitmap(bmp,new Rectangle(Point.Empty,box.Size));bmp.Save(Path.Combine(images,"components.png"));
                }
                var list=box.Controls.OfType<CheckedListBox>().Single();
                var record=box.Controls.OfType<CheckBox>().Single();
                record.Checked=true;list.SetItemChecked(7,false);
                if(record.Checked||record.Enabled){box.DialogResult=DialogResult.Cancel;return;}
                list.SetItemChecked(7,true);record.Checked=true;list.SetItemChecked(9,true);list.SetItemChecked(10,true);list.SetItemChecked(11,true);
                box.DialogResult=DialogResult.OK;
            };
            timer.Start();choose.PerformClick();timer.Dispose();
            Require(history && Catalog.Enabled(features).Contains("ssh") && Catalog.Enabled(features).Contains("remote") && Catalog.Enabled(features).Contains("serial"),"interactive tools");
        }
        f.Hide();
    }
    Require(!folders.Checked && !keys.Checked && !keys.Enabled && !warm.Checked,"opt-in");
    for(int i=0;i<=Build.Max;i++){
        modes.SelectedIndex=i;
        Require(ranges.Enabled==(i==1) && warm.Enabled==(i==2),"mode controls");
    }
    keep.Checked=false;
    folders.Checked=true;
    Require(keys.Enabled,"Win+E");
    if(modes.Items.Count<3){
        bool refused=false;
        try{ Options(Build.Max+1,Defaults,false,false,false); }catch(ArgumentException){refused=true;}
        Require(refused,"package cap");
    }
''')
change('            return Show(true);','''
    Show(true); Show(false);
    Install(Options(Build.Default,Defaults,true,false,false)+Catalog.Options("commands,disk",true),"folders",true);
    Show(true);
    Require(Read("tools","")=="disk,commands" && Read("history","")=="1","tool options");
    CheckPanel(App);
    Require(Hash(Path.Combine(App,"ArkeTools.exe"))==ToolsBuild.Sha,"helper integrity");
    Require(File.ReadAllText(Path.Combine(App,"integration.once"))=="folders","takeover");
    Require(File.Exists(Entry) && File.Exists(DesktopLink) && File.Exists(Preferences) && File.Exists(RestoreLink),"shortcuts");
    string before=File.ReadAllText(Config);
    string remote=Path.Combine(App,"Remote","ArkeRemote.exe"),serial=Path.Combine(App,"Serial","ArkeSerial.exe");
    Require(!File.Exists(remote) && !File.Exists(serial),"optional binaries absent by default");
    string both=Options(Build.Default,Defaults,true,false,false)+Catalog.Options("remote,serial",false);
    if(!Catalog.CanRemote){
        Directory.CreateDirectory(Path.GetDirectoryName(remote));
        File.WriteAllText(remote,"previous manual edition");
        File.WriteAllText(Path.Combine(App,"Remote","personal.txt"),"leave alone");
    }
    Install(both,"keep",false);
    if(!Catalog.CanRemote)Require(!File.Exists(Path.Combine(App,"Remote.pkg")) && File.Exists(Path.Combine(App,"Remote","personal.txt")),"retire previous edition only");
    Require(File.Exists(serial) && File.Exists(remote)==Catalog.CanRemote,"selective install");
    Configure(Options(0,Defaults,false,false,false)+Catalog.Options("remote,serial",false));
    Require(!File.Exists(remote) && File.Exists(serial),"offline only serial");
    Configure(both);
    Require(File.Exists(remote)==Catalog.CanRemote && File.Exists(serial),"reenable components");
    Configure(before);
    Require(!File.Exists(remote) && !File.Exists(serial),"disable on settings");
    if(Catalog.CanRemote){
        string archive=Path.Combine(App,"Remote.pkg");
        byte[] good=File.ReadAllBytes(archive);
        File.WriteAllBytes(archive,new byte[]{0,1,2});
        bool rejected=false;
        try{Configure(both);}catch(InvalidDataException){rejected=true;}
        Require(rejected && !File.Exists(remote) && !File.Exists(serial) && File.ReadAllText(Config)==before,"reject corrupt remote and roll back serial");
        File.WriteAllBytes(archive,good);
    }
    File.WriteAllText(Path.Combine(Programs,"fail.test"),"");
    bool failed=false;
    try {Install(both,"off",true);}catch(IOException){failed=true;}
    Require(failed && File.ReadAllText(Config)==before && File.ReadAllText(Path.Combine(App,"integration.once"))=="folders","rollback");
    Require(!File.Exists(remote) && !File.Exists(serial),"rollback components");
    Require(Hash(Exe)==Build.Sha && Hash(Backup)==Build.Sha,"payload restore");
    Configure(both);
    Remove();
    Require(!File.Exists(remote) && !File.Exists(serial) && !File.Exists(Path.Combine(App,"Serial.pkg")) && !File.Exists(Path.Combine(App,"Remote.pkg")),"uninstall components");
    Require(!PanelFiles.Names.Any(name=>File.Exists(Path.Combine(App,name))),"panel removal");
    Require(!File.Exists(Entry) && !File.Exists(DesktopLink) && !File.Exists(Exe) && !File.Exists(Guard) && !File.Exists(Path.Combine(App,"ArkeTools.exe")) && File.Exists(Path.Combine(Programs,"restore.test")),"uninstall");
    return 0;''')
change('bool silent=args.Length>0 && (args[0]=="--verify" || args[0]=="--install");','bool silent=true;')
assert 'Registry.CurrentUser' not in src
with tempfile.TemporaryDirectory(dir='target') as tmp:
    d=Path(tmp).resolve()
    test=d/'UiTest.cs'
    test.write_text(src,encoding='utf8')
    for mode in range(3):
        build=d/'Build.cs'
        import re
        text=Path('target/distribution/Build.cs').read_text('utf8')
        build.write_text(re.sub(r'Max=\d,Default=\d',f'Max={mode},Default={mode}',text),encoding='utf8')
        exe=d/'Wizard.exe'
        subprocess.run([csc,'/nologo','/utf8output','/target:winexe','/platform:x64','/codepage:65001','/r:System.IO.Compression.dll','/r:System.IO.Compression.FileSystem.dll','/r:Microsoft.CSharp.dll','/out:'+str(exe),'/define:TEST_GUARD;SETUP','/resource:target\\distribution\\payload.zip,payload',Path('distribution/Guard.cs'),Path('distribution/Catalog.cs'),test,build],check=True)
        (d/'fail.test').unlink(missing_ok=True)
        result=subprocess.run([exe],capture_output=True,timeout=80)
        if result.returncode:
            print(result.stderr)
            print((d/'Arke-YSJ-Recovery/recovery.log').read_text('utf8'))
            raise SystemExit(1)
        print('Mode',mode,'UI, optional install, disable/re-enable, package verification, rollback and uninstall OK',flush=True)
