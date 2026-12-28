# 保留源码文件名与行号，便于排查线上崩溃堆栈
-keepattributes SourceFile,LineNumberTable

# 保留所有 JNI 原生方法签名不被 R8 混淆或裁剪（含 Companion 静态桥接方法）
-keepclasseswithmembernames,includedescriptorclasses class * {
    native <methods>;
}
-keep class com.wowtype.ime.core.WowtypeBridge {
    *;
}
-keep class com.wowtype.ime.core.WowtypeBridge$Companion {
    *;
}

# 保留数据模型类避免反射或调试字段被异常裁剪
-keep class com.wowtype.ime.core.FrameDto { *; }
-keep class com.wowtype.ime.core.CandidateDto { *; }
-keep class com.wowtype.ime.core.T9DecodeDto { *; }
-keep class com.wowtype.ime.core.WowtypeInitConfig { *; }

# org.tukaani.xz 在部分 JDK 模块注解上的可选告警忽略
-dontwarn org.tukaani.xz.**
