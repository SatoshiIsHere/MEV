import { SuiClient } from '@mysten/sui/client';

const SUI_TESTNET_RPC = 'https://fullnode.testnet.sui.io:443';

// Cetus Testnet 패키지 주소들
const CETUS_PACKAGES = {
  clmm: '0x0c7ae833c220aa73a3643a0d508afa4ac5d50d97312ea4584e35f9eb21b9df12',
  integrate: '0x2918cf39850de6d5d94d8196dc878c8c722cd79db659318e00bff57fbb4e2ede',
  config: '0xf5ff7d5ba73b581bca6b4b9fa0049cd320360abd154b809f8700a8fd3cfaf7ca'
};

async function findRealCetusPools() {
  console.log('🔍 Direct Cetus Pool Search - Sui Testnet');
  console.log('==========================================');
  
  try {
    const suiClient = new SuiClient({ url: SUI_TESTNET_RPC });
    console.log('✅ Connected to Sui Testnet:', SUI_TESTNET_RPC);
    
    // 1. Cetus 패키지에서 생성된 오브젝트들 조회
    console.log('\n🔍 Searching for objects created by Cetus packages...');
    
    for (const [name, packageId] of Object.entries(CETUS_PACKAGES)) {
      console.log(`\n📦 Checking ${name} package: ${packageId}`);
      
      try {
        // 패키지 정보 조회
        const packageData = await suiClient.getObject({
          id: packageId,
          options: { showContent: true, showType: true }
        });
        
        if (packageData.data) {
          console.log(`✅ ${name} package exists`);
          
          // 이 패키지로 생성된 최근 오브젝트들 검색
          console.log(`🔍 Searching for objects created by ${name} package...`);
          
          // 최근 트랜잭션에서 이 패키지를 사용한 것들 찾기
          const txs = await suiClient.queryTransactionBlocks({
            filter: { InputObject: packageId },
            limit: 10,
            options: { showEffects: true, showObjectChanges: true }
          });
          
          console.log(`Found ${txs.data.length} transactions using ${name} package`);
          
          // 각 트랜잭션에서 생성된 오브젝트들 확인
          for (const tx of txs.data) {
            if (tx.objectChanges) {
              for (const change of tx.objectChanges) {
                if (change.type === 'created' && change.objectType.includes('Pool')) {
                  console.log(`🏊 Found potential pool: ${change.objectId}`);
                  console.log(`   Type: ${change.objectType}`);
                  
                  // 이 오브젝트가 실제로 접근 가능한지 확인
                  try {
                    const poolObj = await suiClient.getObject({
                      id: change.objectId,
                      options: { showContent: true, showType: true, showOwner: true }
                    });
                    
                    if (poolObj.data) {
                      console.log(`✅ Pool object accessible: ${change.objectId}`);
                      console.log(`   Owner: ${JSON.stringify(poolObj.data.owner)}`);
                      console.log(`   Type: ${poolObj.data.type}`);
                      
                      // Rust 코드에서 사용할 수 있는 형태로 출력
                      console.log(`   🦀 For Rust MEV Bot:`);
                      console.log(`   let pool_id = "${change.objectId}".parse::<ObjectID>()?;`);
                    }
                  } catch (error) {
                    console.log(`❌ Pool ${change.objectId} not accessible: ${(error as Error).message}`);
                  }
                }
              }
            }
          }
        } else {
          console.log(`❌ ${name} package not found`);
        }
      } catch (error) {
        console.log(`❌ Error checking ${name} package: ${(error as Error).message}`);
      }
    }
    
    // 2. 알려진 Cetus 관련 타입으로 오브젝트 검색
    console.log('\n🔍 Searching by Cetus pool types...');
    
    const poolTypes = [
      `${CETUS_PACKAGES.clmm}::pool::Pool`,
      `${CETUS_PACKAGES.clmm}::position::Position`,
      `${CETUS_PACKAGES.clmm}::pool::PoolCreatedEvent`
    ];
    
    for (const poolType of poolTypes) {
      console.log(`\n🔍 Searching for type: ${poolType}`);
      
      try {
        // 이 타입의 오브젝트들 검색 (최근 것들만)
        const objects = await suiClient.queryTransactionBlocks({
          filter: { 
            MoveFunction: { 
              package: CETUS_PACKAGES.clmm, 
              module: 'pool', 
              function: 'create_pool' 
            } 
          },
          limit: 5,
          options: { showEffects: true, showObjectChanges: true }
        });
        
        console.log(`Found ${objects.data.length} pool creation transactions`);
        
        for (const tx of objects.data) {
          if (tx.objectChanges) {
            for (const change of tx.objectChanges) {
              if (change.type === 'created') {
                console.log(`🏊 Created object: ${change.objectId}`);
                console.log(`   Type: ${change.objectType}`);
                
                // 실제 풀인지 확인
                if (change.objectType.includes('Pool') || change.objectType.includes('pool')) {
                  console.log(`   🎯 Potential pool found!`);
                  console.log(`   🦀 For Rust: let pool_id = "${change.objectId}".parse::<ObjectID>()?;`);
                }
              }
            }
          }
        }
      } catch (error) {
        console.log(`❌ Error searching ${poolType}: ${(error as Error).message}`);
      }
    }
    
  } catch (error) {
    console.error('❌ Error in direct pool search:', error);
  }
}

// 실행
findRealCetusPools().catch(console.error);
