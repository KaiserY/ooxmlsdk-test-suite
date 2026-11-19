using System;using System.Collections.Generic;using System.Reflection;using System.Runtime.InteropServices;
public static class WordVmlSnapshot {
 static object Get(object o,string n,params object[] a)=>o.GetType().InvokeMember(n,n=="Item"?BindingFlags.InvokeMethod:BindingFlags.GetProperty,null,o,a);
 static void Release(object o){if(o!=null&&Marshal.IsComObject(o))Marshal.FinalReleaseComObject(o);}
 public static object Capture(object doc){var result=new Dictionary<string,object>();object sections=null,content=null;
 try{sections=Get(doc,"Sections");int count=Convert.ToInt32(Get(sections,"Count"));result["section_count"]=count;if(count>16)throw new Exception("bounded section observer");var rows=new List<object>();
 for(int i=1;i<=count;i++){object section=null,range=null,page=null;try{section=Get(sections,"Item",i);range=Get(section,"Range");page=Get(section,"PageSetup");rows.Add(new Dictionary<string,object>{{"index",i},{"start",Get(range,"Start")},{"end",Get(range,"End")},{"section_start",Get(page,"SectionStart")}});}finally{Release(page);Release(range);Release(section);}}result["sections"]=rows;content=Get(doc,"Content");result["word_open_xml"]=Get(content,"WordOpenXML");
 }catch(Exception e){while(e.InnerException!=null)e=e.InnerException;result["error"]=e.ToString();}finally{Release(content);Release(sections);}return result;}
}
