using System;
using System.IO;
using System.Drawing;
using System.Windows.Forms;
using System.Linq;

internal sealed partial class Tools {
    internal bool Busy=>running!=null;
    internal void StopWork(){running?.Cancel();}
    internal void Embed(string name,string query){
        TopLevel=false;FormBorderStyle=FormBorderStyle.None;MinimumSize=Size.Empty;Dock=DockStyle.Fill;
        var frame=(TableLayoutPanel)Controls[0];
        frame.GetControlFromPosition(0,0).Visible=false;
        frame.GetControlFromPosition(1,0).Visible=false;
        frame.RowStyles[0].Height=0;
        frame.ColumnStyles[0].Width=0;
        nav.Visible=false;
        var table=(TableLayoutPanel)frame.GetControlFromPosition(1,1);
        table.RowStyles[0].Height=0;help.Visible=false;
        table.RowStyles[3].Height=32;
        table.Padding=new Padding(7,0,7,3);
        var scroll=new Panel{Dock=DockStyle.Fill,AutoScroll=true};
        frame.Controls.Remove(table);scroll.Controls.Add(table);frame.Controls.Add(scroll,1,1);
        table.MinimumSize=new Size(745,200);
        int ix=pages.IndexOf(name);
        if(ix>=0)nav.SelectedIndex=ix;
        if(name=="search"&&!String.IsNullOrEmpty(query)){
            var field=actions.Controls.OfType<TextBox>().FirstOrDefault();
            if(field!=null)field.Text=query;
        }
        if(name=="commands")table.MinimumSize=new Size(840,265);
        if(name=="preview" && selected.Length==1 && File.Exists(selected[0])){
            var chosen=selected[0];Shown+=(s,e)=>Work(t=>Preview(chosen,0,t));
        }
    }
}
