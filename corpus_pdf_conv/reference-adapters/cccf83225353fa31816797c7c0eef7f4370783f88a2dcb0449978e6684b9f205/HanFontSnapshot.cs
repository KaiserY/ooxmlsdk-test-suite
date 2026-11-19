using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text.RegularExpressions;

public static class HanFontSnapshot {
    static object Get(object target,string name,params object[] args) {
        return target.GetType().InvokeMember(name,name=="Item"||(name=="Range"&&args.Length>0)?BindingFlags.InvokeMethod:BindingFlags.GetProperty,null,target,args);
    }
    static void Release(object value) {
        if(value!=null&&Marshal.IsComObject(value))Marshal.FinalReleaseComObject(value);
    }
    public static object Capture(object document) {
        object paragraphs=null,paragraph=null,range=null,point=null,font=null;
        var rows=new List<object>();
        try {
            paragraphs=Get(document,"Paragraphs");
            for(int i=1;i<=Convert.ToInt32(Get(paragraphs,"Count"));i++) {
                try {
                    paragraph=Get(paragraphs,"Item",i);range=Get(paragraph,"Range");
                    string text=Convert.ToString(Get(range,"Text"));
                    if(!Regex.IsMatch(text,@"^F\d{2}  "))continue;
                    int offset=0;while(offset<text.Length&&text[offset]<0x3400)offset++;
                    if(offset==text.Length)throw new Exception("Missing Han text: "+text);
                    int start=Convert.ToInt32(Get(range,"Start"));point=Get(document,"Range",start+offset,start+offset+1);font=Get(point,"Font");
                    rows.Add(new Dictionary<string,object>{{"label",text.Substring(0,3)},{"text",text},{"font_name",Get(font,"Name")},{"font_name_far_east",Get(font,"NameFarEast")},{"size",Get(font,"Size")},{"bold",Get(font,"Bold")},{"italic",Get(font,"Italic")},{"language",Get(point,"LanguageID")},{"page",Get(point,"Information",3)},{"x",Get(point,"Information",5)},{"y",Get(point,"Information",6)}});
                } finally {Release(font);font=null;Release(point);point=null;Release(range);range=null;Release(paragraph);paragraph=null;}
            }
            if(rows.Count!=23)throw new Exception("Expected23 observed font rows, got "+rows.Count);
            return new Dictionary<string,object>{{"rows",rows},{"observer_culture",System.Globalization.CultureInfo.CurrentCulture.Name}};
        } finally {Release(font);Release(point);Release(range);Release(paragraph);Release(paragraphs);}
    }
}
