import java.lang.foreign.MemoryAddress;

import com.polecatworks.hams.hams_h;

public class MyJava {
    public void howdy() {
        System.out.println("Howdy from JAVA");
        MemoryAddress versionPtr = hams_h.hams_version();
        if (!MemoryAddress.NULL.equals(versionPtr)) {
            try {
                System.out.println("Java Panama libhams version: " + versionPtr.getUtf8String(0));
            } finally {
                hams_h.hams_version_free(versionPtr);
            }
        }
    }

    public static void main(String[] args) {
        System.out.println("HELLO from JAVA");
    }
}
