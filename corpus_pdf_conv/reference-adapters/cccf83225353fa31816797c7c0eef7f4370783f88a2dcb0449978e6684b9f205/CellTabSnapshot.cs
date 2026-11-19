using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.InteropServices;

public static class CellTabSnapshot {
    static object Get(object target,string name,params object[] args) {
        return target.GetType().InvokeMember(name,name=="Item"||name=="Cell"||(name=="Range"&&args.Length>0)?BindingFlags.InvokeMethod:BindingFlags.GetProperty,null,target,args);
    }
    static void Release(object value) {
        if(value!=null&&Marshal.IsComObject(value))Marshal.FinalReleaseComObject(value);
    }
    static object Paragraph(object document,object para,int ordinal,object cell) {
        object range=null,point=null,font=null,format=null,tabs=null;
        try {
            range=Get(para,"Range");int start=Convert.ToInt32(Get(range,"Start")),end=Convert.ToInt32(Get(range,"End"));string text=Convert.ToString(Get(range,"Text"));int offset=0;
            while(offset<text.Length&&(char.IsWhiteSpace(text[offset])||text[offset]=='\a'))offset++;
            if(offset==text.Length)return null;
            point=Get(document,"Range",start+offset,Math.Min(start+offset+1,end));font=Get(point,"Font");format=Get(para,"Format");tabs=Get(format,"TabStops");
            var row=new Dictionary<string,object>{{"ordinal",ordinal},{"text",text},{"first_visible_cp",start+offset},{"page",Get(point,"Information",3)},{"x",Get(point,"Information",5)},{"y",Get(point,"Information",6)},{"font",Get(font,"Name")},{"size",Get(font,"Size")},{"alignment",Get(format,"Alignment")},{"left_indent",Get(format,"LeftIndent")},{"first_line_indent",Get(format,"FirstLineIndent")},{"cell",cell!=null}};
            if(cell!=null)row["cell_width"]=Get(cell,"Width");
            var stops=new List<object>();row["tabs"]=stops;
            for(int i=1;i<=Convert.ToInt32(Get(tabs,"Count"));i++) {
                object tab=null;
                try {tab=Get(tabs,"Item",i);stops.Add(new Dictionary<string,object>{{"position",Get(tab,"Position")},{"alignment",Get(tab,"Alignment")},{"leader",Get(tab,"Leader")}});}
                finally {Release(tab);}
            }
            return row;
        } finally {Release(tabs);Release(format);Release(font);Release(point);Release(range);}
    }
    public static object Capture(object document) {
        object tables=null,table=null,cell=null,range=null,paras=null,para=null;
        var result=new Dictionary<string,object>();var rows=new List<object>();result["rows"]=rows;
        try {
            tables=Get(document,"Tables");int count=Convert.ToInt32(Get(tables,"Count"));result["table_count"]=count;
            if(count>0) {
                table=Get(tables,"Item",1);
                for(int i=1;i<=4;i++) {
                    try {cell=Get(table,"Cell",i,1);range=Get(cell,"Range");paras=Get(range,"Paragraphs");para=Get(paras,"Item",1);rows.Add(Paragraph(document,para,i,cell));}
                    finally {Release(para);para=null;Release(paras);paras=null;Release(range);range=null;Release(cell);cell=null;}
                }
            } else {
                paras=Get(document,"Paragraphs");
                for(int i=1;i<=Convert.ToInt32(Get(paras,"Count"));i++) {
                    try {para=Get(paras,"Item",i);object row=Paragraph(document,para,i,null);if(row!=null)rows.Add(row);}
                    finally {Release(para);para=null;}
                }
            }
            if(rows.Count!=4)throw new Exception("Expected four visible data paragraphs, got "+rows.Count);
            result["observer_culture"]=System.Globalization.CultureInfo.CurrentCulture.Name;
            result["observer_decimal_separator"]=System.Globalization.CultureInfo.CurrentCulture.NumberFormat.NumberDecimalSeparator;
        } finally {Release(para);Release(paras);Release(range);Release(cell);Release(table);Release(tables);}
        return result;
    }
}
