using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.InteropServices;

public static class AddressFieldSnapshot {
    static object Get(object target,string name,params object[] args) {return target.GetType().InvokeMember(name,name=="Item"?BindingFlags.InvokeMethod:BindingFlags.GetProperty,null,target,args);}
    static void Release(object v) {if(v!=null&&Marshal.IsComObject(v))Marshal.FinalReleaseComObject(v);}
    public static object Capture(object document) {
        object fields=null,field=null,code=null,result=null,paragraphs=null,paragraph=null,range=null;
        var output=new Dictionary<string,object>();var rows=new List<object>();output["paragraphs"]=rows;
        try {
            fields=Get(document,"Fields");output["field_count"]=Get(fields,"Count");
            if(Convert.ToInt32(output["field_count"])!=1)throw new Exception("Expected one ADDRESSBLOCK field");
            field=Get(fields,"Item",1);code=Get(field,"Code");result=Get(field,"Result");
            output["code"]=Get(code,"Text");output["result"]=Get(result,"Text");output["locked"]=Get(field,"Locked");
            paragraphs=Get(document,"Paragraphs");int count=Convert.ToInt32(Get(paragraphs,"Count"));output["paragraph_count"]=count;
            for(int i=1;i<=count;i++) {
                try {paragraph=Get(paragraphs,"Item",i);range=Get(paragraph,"Range");rows.Add(new Dictionary<string,object>{{"ordinal",i},{"text",Get(range,"Text")},{"start",Get(range,"Start")},{"end",Get(range,"End")}});}
                finally {Release(range);range=null;Release(paragraph);paragraph=null;}
            }
        } finally {Release(range);Release(paragraph);Release(paragraphs);Release(result);Release(code);Release(field);Release(fields);}
        return output;
    }
}
