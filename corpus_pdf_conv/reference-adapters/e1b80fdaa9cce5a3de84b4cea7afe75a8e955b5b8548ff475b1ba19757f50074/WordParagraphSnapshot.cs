using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.InteropServices;

public static class WordParagraphSnapshot {
    static object Get(object target,string name,params object[] args) {
        return target.GetType().InvokeMember(name,name=="Item"||(name=="Range"&&args.Length>0)?BindingFlags.InvokeMethod:BindingFlags.GetProperty,null,target,args);
    }
    static void Release(object value) {
        if(value!=null&&Marshal.IsComObject(value))Marshal.FinalReleaseComObject(value);
    }
    public static object Capture(object document) {
        var rows=new List<object>();object paras=null;
        try {
            paras=Get(document,"Paragraphs");int count=Convert.ToInt32(Get(paras,"Count"));
            if(count!=8)throw new Exception("Expected eight source paragraphs, observed "+count);
            for(int i=1;i<=count;i++) {
                object para=null,range=null,point=null,font=null,format=null;
                try {
                    para=Get(paras,"Item",i);range=Get(para,"Range");int start=Convert.ToInt32(Get(range,"Start"));
                    int end=Convert.ToInt32(Get(range,"End"));point=Get(document,"Range",start,Math.Min(start+1,end));
                    font=Get(point,"Font");format=Get(para,"Format");
                    rows.Add(new Dictionary<string,object>{{"ordinal",i},{"start",start},{"end",end},
                        {"text",Get(range,"Text")},{"page",Get(point,"Information",3)},
                        {"page_y",Get(point,"Information",6)},{"font",Get(font,"Name")},{"size",Get(font,"Size")},
                        {"line_spacing",Get(format,"LineSpacing")},{"line_spacing_rule",Get(format,"LineSpacingRule")}});
                } finally {Release(format);Release(font);Release(point);Release(range);Release(para);}
            }
        } finally {Release(paras);}
        return rows;
    }
}
